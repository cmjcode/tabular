//! Dialog "Repair host": mesin SSH dan folder clone tempat Merge & Fix/Repair
//! berjalan untuk satu repository. Tersimpan di `git_repos.json`.

use crate::window_egui::style::WindowFit as _;
use std::sync::Arc;

use eframe::egui;
use egui_icons::icons as i;

use super::git_jobs::{self, GitView};
use super::git_review_repair;
use super::ssh_ui::{self, SshLaunch};
use super::style::{self, Tone, tokens};
use super::{Tabular, profiles_ui};
use crate::git::review::MergeRequest;
use crate::git::review::repair_remote::{RemoteRepair, RepairHost};
use crate::ssh_client::SshConn;

/// Hasil tombol Test.
#[derive(Default)]
enum Test {
    #[default]
    Idle,
    Running,
    Passed(String),
    Failed(String),
}

pub struct HostDialog {
    key: String,
    tab_id: usize,
    mr: MergeRequest,
    draft: RepairHost,
    /// Repository ini juga punya clone di komputer ini.
    has_local: bool,
    /// Lanjutkan repair setelah disimpan (dialog dibuka oleh tombolnya).
    resume: bool,
    test: Test,
    /// Naik tiap isian berubah atau tes dimulai: hasil tes lama dibuang.
    serial: u64,
    /// Sambungan dari tes yang lulus, dipakai lagi oleh repair.
    conn: Option<(i64, Arc<SshConn>)>,
}

pub fn open(
    t: &mut Tabular,
    tab_id: usize,
    mr: &MergeRequest,
    key: String,
    has_local: bool,
    resume: bool,
) {
    profiles_ui::ensure_loaded(t);
    let draft = t
        .git
        .store
        .repair_hosts
        .get(&key)
        .cloned()
        .unwrap_or_default();
    t.git.repair_host = Some(HostDialog {
        key,
        tab_id,
        mr: mr.clone(),
        draft,
        has_local,
        resume,
        test: Test::Idle,
        serial: 0,
        conn: None,
    });
}

/// Perintah palette: host untuk MR di tab aktif.
pub fn command(t: &mut Tabular) {
    let tab = t.query_tabs.get(t.active_tab_index).and_then(|q| {
        match q.git_state.as_ref().map(|s| &s.view) {
            Some(GitView::MergeRequest { mr }) => Some((q.id, mr.clone())),
            _ => None,
        }
    });
    match tab {
        Some((tab_id, mr)) => git_review_repair::open_host_dialog(t, tab_id, &mr, false),
        None => t.toasts.info("Open a merge request first"),
    }
}

enum Act {
    Test,
    Save,
    Remove,
    Manage,
    Close,
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    let Some(mut d) = t.git.repair_host.take() else {
        return;
    };
    let mut act = None;
    let mut close = false;
    style::render_modal_backdrop(ctx, "git_repair_host", true);
    egui::Window::new("Repair host")
        .id(egui::Id::new("git_repair_host"))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(480.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, "Repair host", &mut close);
            ui.add_space(tokens::SPACE_SM);
            body(t, ui, &mut d, &mut act);
        });
    if close {
        act = Some(Act::Close);
    }
    match act {
        None => t.git.repair_host = Some(d),
        Some(Act::Close) => {}
        Some(Act::Manage) => {
            profiles_ui::open_window(t);
            t.git.repair_host = Some(d);
        }
        Some(Act::Test) => {
            start_test(t, &mut d);
            t.git.repair_host = Some(d);
        }
        Some(Act::Save) => save(t, d),
        Some(Act::Remove) => {
            if store(t, &d.key, None) {
                t.toasts.success("Repair host removed");
            } else {
                t.git.repair_host = Some(d);
            }
        }
    }
}

fn body(t: &Tabular, ui: &mut egui::Ui, d: &mut HostDialog, act: &mut Option<Act>) {
    let muted = style::theme_muted_text(ui.ctx());
    let small = |s: String| egui::RichText::new(s).size(tokens::TEXT_SMALL).color(muted);
    ui.label(small(format!(
        "Merge & Fix/Repair pulls and runs Claude Code on this machine, in its clone of {}. Git and Claude Code there must already be signed in.",
        d.mr.repo_full_name
    )));
    if d.resume && !d.has_local && !cfg!(any(target_os = "ios", target_os = "android")) {
        ui.label(small(
            "This repository is not on this computer. To repair it here instead, clone it first."
                .to_string(),
        ));
    }
    ui.add_space(tokens::SPACE_MD);
    let before = d.draft.clone();
    egui::Grid::new("git_repair_host_form")
        .num_columns(2)
        .spacing([tokens::SPACE_MD, tokens::SPACE_SM])
        .show(ui, |ui| {
            ui.label("SSH profile:");
            ui.horizontal(|ui| {
                let current = t
                    .profiles
                    .ssh
                    .iter()
                    .find(|p| p.id == Some(d.draft.ssh_profile_id))
                    .map_or("Choose…", |p| p.name.as_str());
                egui::ComboBox::from_id_salt("git_repair_host_profile")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for p in &t.profiles.ssh {
                            if let Some(id) = p.id {
                                ui.selectable_value(&mut d.draft.ssh_profile_id, id, &p.name)
                                    .on_hover_text(format!("{}@{}", p.username, p.host));
                            }
                        }
                    });
                if ui.button("Manage…").clicked() {
                    *act = Some(Act::Manage);
                }
            });
            ui.end_row();
            ui.label("Folder on the host:");
            ui.add(
                egui::TextEdit::singleline(&mut d.draft.remote_path)
                    .hint_text("~/code/my-app")
                    .desired_width(300.0),
            );
            ui.end_row();
            ui.label("Claude Code:");
            ui.add(
                egui::TextEdit::singleline(&mut d.draft.claude_bin)
                    .hint_text("claude")
                    .desired_width(300.0),
            )
            .on_hover_text("Command name or full path on the host");
            ui.end_row();
        });
    if d.has_local {
        ui.checkbox(
            &mut d.draft.prefer,
            "Use this host although the repository is also on this computer",
        );
    }
    if before != d.draft {
        d.test = Test::Idle;
        d.serial += 1;
    }
    let problem = if d.draft.ssh_profile_id <= 0 {
        Some("Choose an SSH profile")
    } else {
        d.draft.validated().err()
    };
    ui.add_space(tokens::SPACE_SM);
    let (tone, line) = match &d.test {
        Test::Running => (Tone::Muted, "Testing…".to_string()),
        Test::Passed(s) => (Tone::Success, s.clone()),
        Test::Failed(s) => (Tone::Danger, s.clone()),
        Test::Idle => (Tone::Muted, problem.unwrap_or_default().to_string()),
    };
    ui.label(
        egui::RichText::new(line)
            .size(tokens::TEXT_SMALL)
            .color(style::tone_color(ui.ctx(), tone)),
    );
    ui.add_space(tokens::SPACE_MD);
    let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        row,
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let ok = problem.is_none();
            let save = if d.resume {
                "Save and continue"
            } else {
                "Save"
            };
            if ui
                .add_enabled(ok, style::btn_primary_ctx(ui.ctx(), save))
                .clicked()
            {
                *act = Some(Act::Save);
            }
            if ui.button("Cancel").clicked() {
                *act = Some(Act::Close);
            }
            let idle = !matches!(d.test, Test::Running);
            if ui
                .add_enabled(ok && idle, egui::Button::new("Test"))
                .on_hover_text("Connect and check the folder, its remote and Claude Code")
                .clicked()
            {
                *act = Some(Act::Test);
            }
            if t.git.store.repair_hosts.contains_key(&d.key)
                && ui
                    .button(i::ICON_DELETE.codepoint)
                    .on_hover_text("Remove this repair host")
                    .clicked()
            {
                *act = Some(Act::Remove);
            }
        },
    );
}

fn start_test(t: &mut Tabular, d: &mut HostDialog) {
    let Ok(host) = d.draft.validated() else {
        return;
    };
    d.serial += 1;
    d.test = Test::Running;
    let serial = d.serial;
    let profile_id = host.ssh_profile_id;
    let launch = SshLaunch {
        profile_id,
        command: None,
        title: String::new(),
        conn: d
            .conn
            .as_ref()
            .filter(|(id, _)| *id == profile_id)
            .map(|(_, c)| c.clone()),
    };
    let connect = ssh_ui::connect_future(t, &launch);
    let mr = d.mr.clone();
    t.spawn_then(
        async move {
            let conn = connect.await.map_err(|e| (e.to_string(), None))?;
            RemoteRepair::check(conn.clone(), host, &mr)
                .await
                .map_err(|e| (e.to_string(), Some(conn)))
        },
        move |t, res| {
            let Some(d) = t.git.repair_host.as_mut().filter(|d| d.serial == serial) else {
                return;
            };
            match res {
                Ok(r) => {
                    let tmux = if r.has_tmux() {
                        "tmux keeps the session when the connection drops."
                    } else {
                        "Without tmux on the host, the session ends when the connection drops."
                    };
                    d.test = Test::Passed(format!("Ready: {}. {tmux}", r.place()));
                    d.conn = Some((profile_id, r.conn()));
                }
                Err((e, conn)) => {
                    d.test = Test::Failed(e);
                    d.conn = conn.map(|c| (profile_id, c));
                }
            }
        },
    );
}

/// Simpan atau hapus host; `false` bila gagal ditulis (nilai lama kembali).
fn store(t: &mut Tabular, key: &str, host: Option<RepairHost>) -> bool {
    let hosts = &mut t.git.store.repair_hosts;
    let old = match host {
        Some(h) => hosts.insert(key.to_string(), h),
        None => hosts.remove(key),
    };
    let Err(e) = t.git.save_store() else {
        return true;
    };
    let hosts = &mut t.git.store.repair_hosts;
    match old {
        Some(h) => hosts.insert(key.to_string(), h),
        None => hosts.remove(key),
    };
    t.toasts.error(e);
    false
}

fn save(t: &mut Tabular, d: HostDialog) {
    let Ok(host) = d.draft.validated() else {
        t.git.repair_host = Some(d);
        return;
    };
    let profile_id = host.ssh_profile_id;
    if !store(t, &d.key, Some(host)) {
        t.git.repair_host = Some(d);
        return;
    }
    if !d.resume {
        t.toasts.success("Repair host saved");
        return;
    }
    let conn = d.conn.filter(|(id, _)| *id == profile_id).map(|(_, c)| c);
    git_jobs::with_tab_state(t, d.tab_id, |t, st| {
        git_review_repair::start_with(t, d.tab_id, st, conn)
    });
}
