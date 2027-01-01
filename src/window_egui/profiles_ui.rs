//! Jendela "SSH & Credential Profiles", pemilih profil di form koneksi, dan
//! penautan profil SSH saat impor. Penyimpanan ada di
//! [`crate::connection_profiles`]; semua akses database lewat job latar.

use std::collections::HashMap;

use eframe::egui;
use egui_icons::icons as i;

#[cfg(not(target_os = "ios"))]
use crate::connection_import::ImportReport;
use crate::connection_profiles::{self, CredentialProfile, SshProfile};
use crate::models::enums::SshAuthMethod;
use crate::models::structs::ConnectionConfig;
use crate::window_egui::Tabular;
use crate::window_egui::style::{self, tokens};

#[derive(Debug, Clone, PartialEq, Eq)]
enum DeleteTarget {
    Ssh(i64, String),
    Credential(i64, String),
}

/// Kunci privat impor untuk form profil SSH yang terbuka.
#[derive(Default)]
struct KeyDraft {
    /// Profil ini sudah punya kunci di secret store.
    saved: bool,
    /// Dipilih dari file, disimpan bersama profil.
    picked: Option<zeroize::Zeroizing<String>>,
    /// Hapus kunci yang tersimpan saat profil disimpan.
    remove: bool,
}

/// State profil di UI.
#[derive(Default)]
pub struct ProfilesUi {
    pub ssh: Vec<SshProfile>,
    pub credentials: Vec<CredentialProfile>,
    loaded: bool,
    loading: bool,
    /// Jendela pengelola terbuka.
    pub open: bool,
    ssh_draft: Option<SshProfile>,
    credential_draft: Option<CredentialProfile>,
    confirm_delete: Option<DeleteTarget>,
    saving: bool,
    key: KeyDraft,
}

/// Muat daftar profil di latar bila belum dimuat.
pub fn ensure_loaded(t: &mut Tabular) {
    if t.profiles.loaded || t.profiles.loading {
        return;
    }
    let Some(pool) = t.db_pool.clone() else {
        return;
    };
    t.profiles.loading = true;
    t.spawn_then(
        async move {
            (
                connection_profiles::list_ssh_profiles(&pool).await,
                connection_profiles::list_credential_profiles(&pool).await,
            )
        },
        |t: &mut Tabular, (ssh, creds)| {
            t.profiles.loading = false;
            t.profiles.loaded = true;
            match ssh {
                Ok(list) => t.profiles.ssh = list,
                Err(e) => t.toasts.error(format!("Could not load SSH profiles: {e}")),
            }
            match creds {
                Ok(list) => t.profiles.credentials = list,
                Err(e) => t
                    .toasts
                    .error(format!("Could not load credential profiles: {e}")),
            }
        },
    );
}

/// Muat ulang daftar profil (setelah simpan/hapus).
pub fn reload(t: &mut Tabular) {
    if t.profiles.loading {
        return;
    }
    t.profiles.loaded = false;
    ensure_loaded(t);
}

/// "Database > SSH & Credential Profiles…".
pub fn open_window(t: &mut Tabular) {
    t.profiles.open = true;
    reload(t);
}

// ─── Helper murni ───────────────────────────────────────────────────────────

/// Id koneksi yang menautkan profil SSH `ssh_profile_id` atau profil
/// kredensial `cred_profile_id`.
pub(crate) fn linked_connection_ids(
    connections: &[ConnectionConfig],
    ssh_profile_id: Option<i64>,
    cred_profile_id: Option<i64>,
) -> Vec<i64> {
    connections
        .iter()
        .filter(|c| {
            (ssh_profile_id.is_some() && c.ssh_profile_id == ssh_profile_id)
                || (cred_profile_id.is_some() && c.credential_profile_id == cred_profile_id)
        })
        .filter_map(|c| c.id)
        .collect()
}

#[cfg(not(target_os = "ios"))]
/// Profil SSH untuk koneksi hasil impor: pakai profil yang cocok (host,
/// port, user), selain itu satu profil baru `<user>@<host>` per bastion.
/// Indeks per koneksi menunjuk ke `existing` lalu `new` (berurutan).
pub(crate) fn profiles_for_import(
    existing: &[SshProfile],
    report: &ImportReport,
) -> (Vec<SshProfile>, Vec<Option<usize>>) {
    let mut new: Vec<SshProfile> = Vec::new();
    let mut links = Vec::with_capacity(report.connections.len());
    for c in &report.connections {
        let Some(t) = &c.ssh else {
            links.push(None);
            continue;
        };
        if let Some(p) =
            connection_profiles::find_matching_ssh_profile(existing, &t.host, &t.port, &t.username)
        {
            links.push(existing.iter().position(|e| std::ptr::eq(e, p)));
            continue;
        }
        if let Some(p) =
            connection_profiles::find_matching_ssh_profile(&new, &t.host, &t.port, &t.username)
        {
            links.push(
                new.iter()
                    .position(|e| std::ptr::eq(e, p))
                    .map(|k| existing.len() + k),
            );
            continue;
        }
        let name = if t.username.is_empty() {
            t.host.clone()
        } else {
            format!("{}@{}", t.username, t.host)
        };
        new.push(SshProfile {
            id: None,
            name,
            host: t.host.clone(),
            port: t.port.clone(),
            username: t.username.clone(),
            auth_method: SshAuthMethod::Key,
            private_key_path: t.key_path.clone(),
            ..Default::default()
        });
        links.push(Some(existing.len() + new.len() - 1));
    }
    (new, links)
}

/// Putus pool dan tunnel koneksi yang menautkan profil yang baru berubah,
/// supaya koneksi berikutnya memakai nilai baru.
fn evict_linked(t: &mut Tabular, ids: &[i64]) {
    for id in ids {
        t.disconnect_connection(*id);
        crate::ssh_tunnel::shutdown_by_id(*id);
    }
}

// ─── Pemilih di form koneksi ────────────────────────────────────────────────

/// Baris "SSH Profile:" di grid form koneksi. `true` bila profil ditautkan
/// (field SSH tampil read-only).
pub(crate) fn ssh_picker(
    ui: &mut egui::Ui,
    cfg: &mut ConnectionConfig,
    profiles: &[SshProfile],
) -> bool {
    ui.label("SSH Profile:");
    let current = cfg
        .ssh_profile_id
        .map(|id| profiles.iter().find(|p| p.id == Some(id)));
    let text = match current {
        None => "None".to_string(),
        Some(Some(p)) => p.name.clone(),
        Some(None) => "Missing profile".to_string(),
    };
    let mut pick: Option<Option<i64>> = None;
    egui::ComboBox::from_id_salt("conn_ssh_profile")
        .selected_text(text)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(cfg.ssh_profile_id.is_none(), "None")
                .clicked()
            {
                pick = Some(None);
            }
            for p in profiles {
                if ui
                    .selectable_label(cfg.ssh_profile_id == p.id, p.name.as_str())
                    .clicked()
                {
                    pick = Some(p.id);
                }
            }
        });
    ui.end_row();
    if let Some(choice) = pick {
        cfg.ssh_profile_id = choice;
        if let Some(p) = choice.and_then(|id| profiles.iter().find(|p| p.id == Some(id))) {
            // Hanya untuk tampilan; nilai sebenarnya dipasang lagi saat dimuat.
            let _ = connection_profiles::apply_profiles(cfg, Some(p), None);
        }
    }
    cfg.ssh_profile_id.is_some()
}

/// Baris SSH read-only untuk koneksi yang menautkan profil.
pub(crate) fn ssh_readonly_rows(ui: &mut egui::Ui, cfg: &ConnectionConfig) {
    let auth = match cfg.ssh_auth_method {
        SshAuthMethod::Key => "Private key",
        SshAuthMethod::Password => "Password",
    };
    for (label, value) in [
        ("SSH Host:", cfg.ssh_host.as_str()),
        ("SSH Port:", cfg.ssh_port.as_str()),
        ("SSH Username:", cfg.ssh_username.as_str()),
        ("SSH Auth Method:", auth),
        ("SSH Key Path:", cfg.ssh_private_key.as_str()),
        ("SSH Jump Host:", cfg.ssh_jump_host.as_str()),
    ] {
        ui.label(label);
        ui.add_enabled(false, egui::Label::new(value));
        ui.end_row();
    }
    ui.label("");
    ui.label(
        egui::RichText::new("Edit these in Database > SSH & Credential Profiles.")
            .size(tokens::TEXT_SMALL)
            .weak(),
    );
    ui.end_row();
}

/// Baris "Credentials:" di grid form koneksi. `true` bila profil kredensial
/// ditautkan (username dan password diambil dari profil).
pub(crate) fn credential_picker(
    ui: &mut egui::Ui,
    cfg: &mut ConnectionConfig,
    profiles: &[CredentialProfile],
) -> bool {
    ui.label("Credentials:");
    let current = cfg
        .credential_profile_id
        .map(|id| profiles.iter().find(|p| p.id == Some(id)));
    let text = match current {
        None => "Enter below".to_string(),
        Some(Some(p)) => p.name.clone(),
        Some(None) => "Missing profile".to_string(),
    };
    let mut pick: Option<Option<i64>> = None;
    egui::ComboBox::from_id_salt("conn_credential_profile")
        .selected_text(text)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(cfg.credential_profile_id.is_none(), "Enter below")
                .clicked()
            {
                pick = Some(None);
            }
            for p in profiles {
                if ui
                    .selectable_label(cfg.credential_profile_id == p.id, p.name.as_str())
                    .clicked()
                {
                    pick = Some(p.id);
                }
            }
        });
    ui.end_row();
    if let Some(choice) = pick {
        cfg.credential_profile_id = choice;
        match choice.and_then(|id| profiles.iter().find(|p| p.id == Some(id))) {
            Some(p) => {
                let _ = connection_profiles::apply_profiles(cfg, None, Some(p));
            }
            // Lepas tautan: password profil tidak tertinggal di form.
            None => cfg.password.clear(),
        }
    }
    cfg.credential_profile_id.is_some()
}

// ─── Jendela pengelola ──────────────────────────────────────────────────────

enum Act {
    SaveSsh(SshProfile),
    SaveCredential(CredentialProfile),
    AskDelete(DeleteTarget),
    EditSsh(SshProfile),
    PickKey,
    ForgetHost(SshProfile),
}

fn usage(connections: &[ConnectionConfig]) -> (HashMap<i64, usize>, HashMap<i64, usize>) {
    let mut ssh = HashMap::new();
    let mut cred = HashMap::new();
    for c in connections {
        if let Some(id) = c.ssh_profile_id {
            *ssh.entry(id).or_insert(0) += 1;
        }
        if let Some(id) = c.credential_profile_id {
            *cred.entry(id).or_insert(0) += 1;
        }
    }
    (ssh, cred)
}

fn used_by(n: usize) -> String {
    match n {
        0 => "Not used".to_string(),
        1 => "Used by 1 connection".to_string(),
        n => format!("Used by {n} connections"),
    }
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    if !t.profiles.open {
        return;
    }
    ensure_loaded(t);
    let (ssh_use, cred_use) = usage(&t.connections);
    let mut acts: Vec<Act> = Vec::new();
    let mut open = true;
    let state = &mut t.profiles;
    egui::Window::new("SSH & Credential Profiles")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("connection_profiles_window"))
        .default_size([560.0, 480.0])
        .min_width(440.0)
        .show(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                "SSH & Credential Profiles",
                &mut header_close,
            );
            if header_close {
                open = false;
            }

            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| body(ui, state, &ssh_use, &cred_use, &mut acts));
        });
    if !open {
        t.profiles.open = false;
        t.profiles.ssh_draft = None;
        t.profiles.credential_draft = None;
    }
    if let Some(target) = t.profiles.confirm_delete.clone() {
        let name = match &target {
            DeleteTarget::Ssh(_, n) | DeleteTarget::Credential(_, n) => n.clone(),
        };
        match style::confirm_dialog(
            ctx,
            "connection_profile_delete",
            "Delete profile",
            &format!("Delete the profile \"{name}\"? Its saved password is removed too."),
            "Delete",
        ) {
            style::ConfirmChoice::Pending => {}
            style::ConfirmChoice::Cancelled => t.profiles.confirm_delete = None,
            style::ConfirmChoice::Confirmed => {
                t.profiles.confirm_delete = None;
                delete(t, target);
            }
        }
    }
    for a in acts {
        match a {
            Act::SaveSsh(p) => save_ssh(t, p),
            Act::SaveCredential(p) => save_credential(t, p),
            Act::AskDelete(target) => ask_delete(t, target),
            Act::EditSsh(p) => edit_ssh(t, p),
            Act::PickKey => pick_key(t),
            Act::ForgetHost(p) => forget_host(t, p),
        }
    }
}

fn list_header_with_add(ui: &mut egui::Ui, title: &str, add_label: &str) -> bool {
    let mut add = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(tokens::TEXT_TITLE).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add = ui
                .button(format!("{} {add_label}", i::ICON_ADD.codepoint))
                .clicked();
        });
    });
    add
}

fn body(
    ui: &mut egui::Ui,
    st: &mut ProfilesUi,
    ssh_use: &HashMap<i64, usize>,
    cred_use: &HashMap<i64, usize>,
    acts: &mut Vec<Act>,
) {
    ui.label(
        egui::RichText::new(
            "Connections that use a profile take its values when they connect. Passwords are kept in the secret store.",
        )
        .size(tokens::TEXT_SMALL)
        .weak(),
    );
    ui.add_space(tokens::SPACE_MD);

    if list_header_with_add(ui, "SSH profiles", "Add SSH Profile") {
        st.key = KeyDraft::default();
        st.ssh_draft = Some(SshProfile {
            port: "22".into(),
            ..Default::default()
        });
    }
    if st.ssh.is_empty() && st.loaded {
        ui.label(egui::RichText::new("No SSH profiles yet.").weak());
    }
    for p in &st.ssh {
        let id = p.id.unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&p.name).strong());
            ui.label(egui::RichText::new(format!("{}@{}:{}", p.username, p.host, p.port)).weak());
            ui.label(
                egui::RichText::new(used_by(ssh_use.get(&id).copied().unwrap_or(0)))
                    .size(tokens::TEXT_SMALL)
                    .weak(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(i::ICON_DELETE.codepoint)
                    .on_hover_text("Delete")
                    .clicked()
                {
                    acts.push(Act::AskDelete(DeleteTarget::Ssh(id, p.name.clone())));
                }
                if ui
                    .button(i::ICON_EDIT.codepoint)
                    .on_hover_text("Edit")
                    .clicked()
                {
                    acts.push(Act::EditSsh(p.clone()));
                }
                if ui
                    .button(i::ICON_LOCK_RESET.codepoint)
                    .on_hover_text("Forget Host Key")
                    .clicked()
                {
                    acts.push(Act::ForgetHost(p.clone()));
                }
            });
        });
    }
    if let Some(d) = st.ssh_draft.as_mut() {
        let mut save = false;
        let mut cancel = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            egui::Grid::new("ssh_profile_form")
                .num_columns(2)
                .spacing([tokens::SPACE_MD, tokens::SPACE_SM])
                .show(ui, |ui| {
                    ui.label("Name:");
                    ui.text_edit_singleline(&mut d.name);
                    ui.end_row();
                    ui.label("Host:");
                    ui.text_edit_singleline(&mut d.host);
                    ui.end_row();
                    ui.label("Port:");
                    ui.text_edit_singleline(&mut d.port);
                    ui.end_row();
                    ui.label("Username:");
                    ui.text_edit_singleline(&mut d.username);
                    ui.end_row();
                    ui.label("Auth Method:");
                    egui::ComboBox::from_id_salt("ssh_profile_auth")
                        .selected_text(match d.auth_method {
                            SshAuthMethod::Key => "Private key",
                            SshAuthMethod::Password => "Password",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut d.auth_method,
                                SshAuthMethod::Key,
                                "Private key",
                            );
                            ui.selectable_value(
                                &mut d.auth_method,
                                SshAuthMethod::Password,
                                "Password",
                            );
                        });
                    ui.end_row();
                    match d.auth_method {
                        SshAuthMethod::Key => {
                            ui.label("Key Path:");
                            ui.text_edit_singleline(&mut d.private_key_path);
                            ui.end_row();
                            ui.label("Imported Key:").on_hover_text(IMPORTED_KEY_HINT);
                            imported_key_row(ui, &mut st.key, acts);
                        }
                        SshAuthMethod::Password => {
                            ui.label("Password:");
                            style::password_field_with_reveal(
                                ui,
                                &mut d.password,
                                egui::Id::new("ssh_profile_password_reveal"),
                            );
                        }
                    }
                    ui.end_row();
                    ui.label("Jump Host:");
                    ui.add(
                        egui::TextEdit::singleline(&mut d.jump_host)
                            .hint_text("bastion.corp.com:22 (optional)"),
                    );
                    ui.end_row();
                    ui.label("Options:");
                    ui.checkbox(&mut d.accept_unknown_host_keys, "Allow unknown host keys");
                    ui.end_row();
                });
            ui.horizontal(|ui| {
                let ok = !d.name.trim().is_empty() && !d.host.trim().is_empty() && !st.saving;
                save = ui.add_enabled(ok, egui::Button::new("Save")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if save {
            acts.push(Act::SaveSsh(d.clone()));
        }
        if cancel {
            st.ssh_draft = None;
        }
    }

    ui.add_space(tokens::SPACE_XL);
    if list_header_with_add(ui, "Credential profiles", "Add Credential Profile") {
        st.credential_draft = Some(CredentialProfile::default());
    }
    if st.credentials.is_empty() && st.loaded {
        ui.label(egui::RichText::new("No credential profiles yet.").weak());
    }
    for p in &st.credentials {
        let id = p.id.unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&p.name).strong());
            ui.label(egui::RichText::new(&p.username).weak());
            ui.label(
                egui::RichText::new(used_by(cred_use.get(&id).copied().unwrap_or(0)))
                    .size(tokens::TEXT_SMALL)
                    .weak(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(i::ICON_DELETE.codepoint)
                    .on_hover_text("Delete")
                    .clicked()
                {
                    acts.push(Act::AskDelete(DeleteTarget::Credential(id, p.name.clone())));
                }
                if ui
                    .button(i::ICON_EDIT.codepoint)
                    .on_hover_text("Edit")
                    .clicked()
                {
                    st.credential_draft = Some(p.clone());
                }
            });
        });
    }
    if let Some(d) = st.credential_draft.as_mut() {
        let mut save = false;
        let mut cancel = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            egui::Grid::new("credential_profile_form")
                .num_columns(2)
                .spacing([tokens::SPACE_MD, tokens::SPACE_SM])
                .show(ui, |ui| {
                    ui.label("Name:");
                    ui.text_edit_singleline(&mut d.name);
                    ui.end_row();
                    ui.label("Username:");
                    ui.text_edit_singleline(&mut d.username);
                    ui.end_row();
                    ui.label("Password:");
                    ui.add_enabled_ui(d.password_command.trim().is_empty(), |ui| {
                        style::password_field_with_reveal(
                            ui,
                            &mut d.password,
                            egui::Id::new("credential_profile_password_reveal"),
                        );
                    });
                    ui.end_row();
                    ui.label("Password command:")
                        .on_hover_text(PASSWORD_COMMAND_HINT);
                    ui.add(
                        egui::TextEdit::singleline(&mut d.password_command)
                            .hint_text("op read op://Private/db/password")
                            .desired_width(320.0),
                    )
                    .on_hover_text(PASSWORD_COMMAND_HINT);
                    ui.end_row();
                });
            if !d.password_command.trim().is_empty() {
                ui.label(
                    egui::RichText::new(
                        "The command runs when a connection opens; its output is used as the \
                         password and kept in memory for 10 minutes.",
                    )
                    .size(tokens::TEXT_CAPTION)
                    .color(style::theme_muted_text(ui.ctx())),
                );
            }
            ui.horizontal(|ui| {
                let ok = !d.name.trim().is_empty() && !st.saving;
                save = ui.add_enabled(ok, egui::Button::new("Save")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if save {
            acts.push(Act::SaveCredential(d.clone()));
        }
        if cancel {
            st.credential_draft = None;
        }
    }
}

const PASSWORD_COMMAND_HINT: &str = "A command that prints the password, used instead of the saved password. \
Examples:\n\
1Password: op read op://Private/db/password\n\
Vault: vault kv get -field=password secret/db\n\
AWS RDS IAM: aws rds generate-db-auth-token --hostname HOST --port 5432 --username USER";

/// Setelah profil tersimpan: putus koneksi yang menautkannya, muat ulang
/// koneksi (nilai profil baru) dan daftar profil.
fn after_save(t: &mut Tabular, ssh_id: Option<i64>, cred_id: Option<i64>) {
    // Perintah password bisa berubah: hasil lama jangan dipakai lagi.
    if cred_id.is_some() {
        crate::credential_command::forget(None);
    }
    let ids = linked_connection_ids(&t.connections, ssh_id, cred_id);
    evict_linked(t, &ids);
    if !ids.is_empty() {
        crate::sidebar_database::load_connections(t);
    }
    reload(t);
}

const IMPORTED_KEY_HINT: &str = "Used by SSH sessions in the Terminal and by Merge & Fix/Repair on a \
remote host. Kept in the secret store and used instead of the key path. Needed on iPad, where files have no fixed path.";

fn imported_key_row(ui: &mut egui::Ui, key: &mut KeyDraft, acts: &mut Vec<Act>) {
    ui.horizontal(|ui| {
        let has = key.picked.is_some() || (key.saved && !key.remove);
        ui.label(match (&key.picked, has) {
            (Some(_), _) => "Ready to save",
            (None, true) => "Saved",
            (None, false) => "None",
        });
        if ui.button("Import Private Key…").clicked() {
            acts.push(Act::PickKey);
        }
        if has && ui.button("Remove").clicked() {
            key.picked = None;
            key.remove = key.saved;
        }
    });
}

/// Buka form untuk `p`; ada tidaknya kunci impor dibaca di latar.
fn edit_ssh(t: &mut Tabular, p: SshProfile) {
    let id = p.id;
    t.profiles.key = KeyDraft::default();
    t.profiles.ssh_draft = Some(p);
    let Some(id) = id else { return };
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                crate::secrets::get_secret(&connection_profiles::ssh_key_secret_name(id)).is_some()
            })
            .await
            .unwrap_or(false)
        },
        move |t: &mut Tabular, saved| {
            if t.profiles.ssh_draft.as_ref().and_then(|d| d.id) == Some(id) {
                t.profiles.key.saved = saved;
            }
        },
    );
}

fn pick_key(t: &mut Tabular) {
    let Some(path) = crate::rfd::FileDialog::new().pick_file() else {
        return;
    };
    t.spawn_then(
        async move {
            let text = tokio::fs::read_to_string(&path)
                .await
                .map(zeroize::Zeroizing::new)
                .map_err(|e| format!("Could not read the key file: {e}"))?;
            crate::ssh_client::check_private_key(&text).map_err(|e| e.to_string())?;
            Ok(text)
        },
        |t: &mut Tabular, res: Result<zeroize::Zeroizing<String>, String>| match res {
            Ok(text) => t.profiles.key.picked = Some(text),
            Err(e) => t.toasts.error(e),
        },
    );
}

/// Lupakan sidik jari host profil ini (kunci server memang diganti).
fn forget_host(t: &mut Tabular, p: SshProfile) {
    let dir = crate::config::get_data_dir();
    let host = p.host.trim().to_string();
    let port = p.port.trim().parse().unwrap_or(22);
    let name = host.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                crate::ssh_client::known_hosts::KnownHosts::in_dir(&dir).forget(&host, port)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
        },
        move |t: &mut Tabular, res: Result<bool, String>| match res {
            Ok(true) => t.toasts.success(format!(
                "Forgot the host key of {name}. The next SSH session asks again."
            )),
            Ok(false) => t.toasts.info(format!("No host key is saved for {name}")),
            Err(e) => t
                .toasts
                .error(format!("Could not forget the host key: {e}")),
        },
    );
}

/// Simpan profil lalu kunci imporannya (perlu id profil).
async fn store_ssh(
    pool: &sqlx::SqlitePool,
    p: &SshProfile,
    picked: Option<zeroize::Zeroizing<String>>,
    remove: bool,
) -> Result<(i64, Option<String>), String> {
    let id = connection_profiles::save_ssh_profile(pool, p).await?;
    let key_error = tokio::task::spawn_blocking(move || match picked {
        Some(pem) => crate::ssh_client::save_imported_key(id, &pem)
            .err()
            .map(|e| e.to_string()),
        None => {
            if remove {
                crate::secrets::delete_secret(&connection_profiles::ssh_key_secret_name(id));
            }
            None
        }
    })
    .await
    .unwrap_or_else(|e| Some(e.to_string()));
    Ok((id, key_error))
}

fn save_ssh(t: &mut Tabular, p: SshProfile) {
    let Some(pool) = t.db_pool.clone() else {
        t.toasts
            .error("Could not save the SSH profile: the local database is not available.");
        return;
    };
    let picked = t.profiles.key.picked.clone();
    let remove = t.profiles.key.remove;
    t.profiles.saving = true;
    t.spawn_then(
        async move { store_ssh(&pool, &p, picked, remove).await },
        |t: &mut Tabular, res| {
            t.profiles.saving = false;
            match res {
                // Profil tersimpan, kuncinya tidak: form tetap terbuka dengan id
                // barunya supaya Save berikutnya tidak membuat profil kedua.
                Ok((id, Some(e))) => {
                    if let Some(d) = t.profiles.ssh_draft.as_mut() {
                        d.id = Some(id);
                    }
                    t.toasts
                        .error(format!("The SSH profile was saved without its key: {e}"));
                    after_save(t, Some(id), None);
                }
                Ok((id, None)) => {
                    t.profiles.ssh_draft = None;
                    t.profiles.key = KeyDraft::default();
                    t.toasts.success("SSH profile saved".to_string());
                    after_save(t, Some(id), None);
                }
                Err(e) => t
                    .toasts
                    .error(format!("Could not save the SSH profile: {e}")),
            }
        },
    );
}

fn save_credential(t: &mut Tabular, p: CredentialProfile) {
    let Some(pool) = t.db_pool.clone() else {
        t.toasts
            .error("Could not save the credential profile: the local database is not available.");
        return;
    };
    t.profiles.saving = true;
    t.spawn_then(
        async move { connection_profiles::save_credential_profile(&pool, &p).await },
        |t: &mut Tabular, res| {
            t.profiles.saving = false;
            match res {
                Ok(id) => {
                    t.profiles.credential_draft = None;
                    t.toasts.success("Credential profile saved".to_string());
                    after_save(t, None, Some(id));
                }
                Err(e) => t
                    .toasts
                    .error(format!("Could not save the credential profile: {e}")),
            }
        },
    );
}

/// Profil yang masih dipakai ditolak dengan daftar koneksinya; selain itu
/// minta konfirmasi.
fn ask_delete(t: &mut Tabular, target: DeleteTarget) {
    let (ssh, cred) = match &target {
        DeleteTarget::Ssh(id, _) => (Some(*id), None),
        DeleteTarget::Credential(id, _) => (None, Some(*id)),
    };
    let names: Vec<String> = t
        .connections
        .iter()
        .filter(|c| {
            (ssh.is_some() && c.ssh_profile_id == ssh)
                || (cred.is_some() && c.credential_profile_id == cred)
        })
        .map(|c| c.name.clone())
        .collect();
    if names.is_empty() {
        t.profiles.confirm_delete = Some(target);
    } else {
        t.toasts
            .error(connection_profiles::ProfileInUse(names).to_string());
    }
}

fn delete(t: &mut Tabular, target: DeleteTarget) {
    let Some(pool) = t.db_pool.clone() else {
        t.toasts
            .error("Could not delete the profile: the local database is not available.");
        return;
    };
    t.spawn_then(
        async move {
            match target {
                DeleteTarget::Ssh(id, _) => {
                    connection_profiles::delete_ssh_profile(&pool, id).await
                }
                DeleteTarget::Credential(id, _) => {
                    connection_profiles::delete_credential_profile(&pool, id).await
                }
            }
        },
        |t: &mut Tabular, res| {
            match res {
                Ok(()) => t.toasts.success("Profile deleted".to_string()),
                Err(e) => t.toasts.error(e.to_string()),
            }
            reload(t);
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection_import::{ImportedConnection, SshTunnel};

    fn conn(id: i64, ssh: Option<i64>, cred: Option<i64>) -> ConnectionConfig {
        ConnectionConfig {
            id: Some(id),
            ssh_profile_id: ssh,
            credential_profile_id: cred,
            ..Default::default()
        }
    }

    fn behind(name: &str, host: &str, user: &str) -> ImportedConnection {
        ImportedConnection {
            name: name.to_string(),
            folder: None,
            dsn: crate::deeplink::parse_dsn(&format!("postgres://db-{name}:5432/x")).expect("dsn"),
            ssh: Some(SshTunnel {
                host: host.to_string(),
                port: "22".to_string(),
                username: user.to_string(),
                key_path: String::new(),
            }),
        }
    }

    #[test]
    fn import_reuses_matching_ssh_profile() {
        let existing = vec![SshProfile {
            id: Some(9),
            name: "bastion".into(),
            host: "bastion.example".into(),
            port: "22".into(),
            username: "deploy".into(),
            ..Default::default()
        }];
        let report = ImportReport {
            connections: (0..10)
                .map(|n| behind(&format!("c{n}"), "BASTION.example", "deploy"))
                .collect(),
            skipped: Vec::new(),
        };
        let (new, links) = profiles_for_import(&existing, &report);
        assert!(new.is_empty());
        assert_eq!(links, vec![Some(0); 10]);
    }

    #[test]
    fn import_creates_one_profile_per_bastion() {
        let mut report = ImportReport {
            connections: vec![
                behind("a", "b1.example", "deploy"),
                behind("b", "b1.example", "deploy"),
                behind("c", "b2.example", "ops"),
            ],
            skipped: Vec::new(),
        };
        report.connections.push(ImportedConnection {
            ssh: None,
            ..behind("d", "x", "y")
        });
        let (new, links) = profiles_for_import(&[], &report);
        assert_eq!(new.len(), 2);
        assert_eq!(new[0].name, "deploy@b1.example");
        assert_eq!(new[1].name, "ops@b2.example");
        assert_eq!(links, vec![Some(0), Some(0), Some(1), None]);
    }

    #[test]
    fn saving_profile_evicts_linked_pools() {
        let conns = vec![
            conn(1, Some(7), None),
            conn(2, None, Some(3)),
            conn(3, Some(7), Some(3)),
            conn(4, None, None),
        ];
        assert_eq!(linked_connection_ids(&conns, Some(7), None), vec![1, 3]);
        assert_eq!(linked_connection_ids(&conns, None, Some(3)), vec![2, 3]);
        assert!(linked_connection_ids(&conns, None, None).is_empty());
        assert!(linked_connection_ids(&conns, Some(99), None).is_empty());
    }

    #[test]
    fn used_by_text() {
        assert_eq!(used_by(0), "Not used");
        assert_eq!(used_by(1), "Used by 1 connection");
        assert_eq!(used_by(3), "Used by 3 connections");
    }
}
