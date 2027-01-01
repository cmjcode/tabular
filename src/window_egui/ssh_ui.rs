//! Sesi SSH di panel terminal: pemilih profil, dan dialog yang menjawab
//! pertanyaan tugas jaringan (host baru, passphrase kunci).
//!
//! Tugas jaringan mengirim [`SshQuestion`] lewat kanal dan menunggu; dialog
//! dilukis dari loop utama. Menutup dialog menjatuhkan `reply` = menolak.

use crate::window_egui::style::WindowFit as _;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, mpsc};

use eframe::egui;
use egui_icons::icons as i;
use zeroize::{Zeroize, Zeroizing};

use super::style::{self, tokens};
use super::{Tabular, profiles_ui, terminal_ui};
use crate::ssh_client::{self, Ask, SshConn, SshError, SshQuestion};

/// Sesi SSH yang bisa dijalankan ulang (Reconnect).
#[derive(Clone)]
pub(crate) struct SshLaunch {
    pub profile_id: i64,
    /// `None` = login shell.
    pub command: Option<String>,
    pub title: String,
    /// Sambungan yang sudah terbuka, dipakai selama masih hidup.
    pub conn: Option<Arc<SshConn>>,
}

pub(crate) struct SshUi {
    tx: mpsc::Sender<SshQuestion>,
    rx: mpsc::Receiver<SshQuestion>,
    queue: VecDeque<SshQuestion>,
    /// Nomor pertanyaan, supaya dialog berikutnya punya id egui sendiri.
    serial: u64,
    input: String,
    pub(crate) picker_open: bool,
}

impl Default for SshUi {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            queue: VecDeque::new(),
            serial: 0,
            input: String::new(),
            picker_open: false,
        }
    }
}

/// Penerima pertanyaan untuk tugas jaringan.
pub(crate) fn asker(t: &Tabular) -> Ask {
    let tx = Mutex::new(t.terminal.ssh.tx.clone());
    let ctx: Arc<OnceLock<egui::Context>> = t.terminal.ctx_slot();
    Arc::new(move |q| {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(q);
        }
        if let Some(ctx) = ctx.get() {
            ctx.request_repaint();
        }
    })
}

/// Future sambungan untuk `launch`; tidak ada I/O sebelum di-`await`.
pub(crate) fn connect_future(
    t: &Tabular,
    launch: &SshLaunch,
) -> impl Future<Output = Result<Arc<SshConn>, SshError>> + Send + 'static {
    let pool = t.db_pool.clone();
    let dir = crate::config::get_data_dir();
    let ask = asker(t);
    let id = launch.profile_id;
    let open = launch.conn.clone().filter(|c| !c.is_closed());
    async move {
        if let Some(conn) = open {
            return Ok(conn);
        }
        let pool =
            pool.ok_or_else(|| SshError::Io("The local database is not available".into()))?;
        ssh_client::connect_profile(&pool, id, dir, ask)
            .await
            .map(Arc::new)
    }
}

/// "New SSH Session…".
pub fn open_picker(t: &mut Tabular) {
    profiles_ui::ensure_loaded(t);
    t.terminal.ssh.picker_open = true;
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    while let Ok(q) = t.terminal.ssh.rx.try_recv() {
        t.terminal.ssh.queue.push_back(q);
    }
    if render_question(&mut t.terminal.ssh, ctx) && t.terminal.visible {
        // Dialog mengambil fokus; kembalikan supaya bisa langsung mengetik.
        t.terminal.focus_requested = true;
    }
    render_picker(t, ctx);
}

fn window(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    body: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut close = false;
    egui::Window::new(title)
        .id(id)
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(420.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, title, &mut close);
            ui.add_space(tokens::SPACE_MD);
            body(ui);
        });
    close
}

/// Baris tombol kanan: `(utama, batal)` diklik.
fn buttons(ui: &mut egui::Ui, primary: &str) -> (bool, bool) {
    ui.add_space(tokens::SPACE_MD);
    let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        row,
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let ok = ui.add(style::btn_primary_ctx(ui.ctx(), primary)).clicked();
            (ok, ui.button("Cancel").clicked())
        },
    )
    .inner
}

fn muted(ui: &egui::Ui, text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text)
        .size(tokens::TEXT_SMALL)
        .color(style::theme_muted_text(ui.ctx()))
}

/// `true` bila sebuah pertanyaan baru saja dijawab.
fn render_question(st: &mut SshUi, ctx: &egui::Context) -> bool {
    // Tugas yang sudah berhenti menunggu (timeout, sesi ditutup) tidak perlu
    // dijawab lagi.
    while st.queue.front().is_some_and(is_abandoned) {
        next_question(st);
    }
    let Some(q) = st.queue.front() else {
        return false;
    };
    let id = egui::Id::new(("ssh_question", st.serial));
    style::render_modal_backdrop(ctx, "ssh_question", true);
    let mut answer: Option<bool> = None;
    let closed = match q {
        SshQuestion::HostKey {
            host,
            algorithm,
            fingerprint,
            ..
        } => window(ctx, id, "Trust this host?", |ui| {
            ui.label(format!("This is the first connection to {host}."));
            ui.add_space(tokens::SPACE_SM);
            ui.label(
                egui::RichText::new(format!("{algorithm}\n{fingerprint}"))
                    .family(egui::FontFamily::Monospace)
                    .size(tokens::TEXT_SMALL),
            );
            ui.add_space(tokens::SPACE_SM);
            ui.label(muted(
                ui,
                "Check the fingerprint on the server before you trust it. Tabular remembers it and refuses a different key later.",
            ));
            match buttons(ui, "Trust and connect") {
                (true, _) => answer = Some(true),
                (_, true) => answer = Some(false),
                _ => {}
            }
        }),
        SshQuestion::Passphrase { host, retry, .. } => {
            let input = &mut st.input;
            window(ctx, id, "Unlock SSH key", |ui| {
                ui.label(if *retry {
                    format!("That passphrase did not unlock the key for {host}. Try again.")
                } else {
                    format!("Passphrase of the private key for {host}:")
                });
                ui.add_space(tokens::SPACE_XS);
                let resp = ui.add(
                    egui::TextEdit::singleline(input)
                        .id(id.with("input"))
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                if !resp.has_focus() && !resp.lost_focus() {
                    resp.request_focus();
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    answer = Some(true);
                }
                ui.add_space(tokens::SPACE_SM);
                ui.label(muted(ui, "Tabular does not save the passphrase."));
                match buttons(ui, "Unlock") {
                    (true, _) => answer = Some(true),
                    (_, true) => answer = Some(false),
                    _ => {}
                }
            })
        }
    };
    if closed {
        answer = Some(false);
    }
    let Some(yes) = answer else {
        return false;
    };
    // Undo TextEdit menyimpan salinan isi kolom.
    ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id.with("input")));
    let input = std::mem::take(&mut st.input);
    match next_question(st) {
        Some(SshQuestion::HostKey { reply, .. }) => {
            let _ = reply.send(yes);
        }
        Some(SshQuestion::Passphrase { reply, .. }) => {
            let input = Zeroizing::new(input);
            if yes {
                let _ = reply.send(input);
            }
        }
        None => {}
    }
    true
}

fn is_abandoned(q: &SshQuestion) -> bool {
    match q {
        SshQuestion::HostKey { reply, .. } => reply.is_closed(),
        SshQuestion::Passphrase { reply, .. } => reply.is_closed(),
    }
}

fn next_question(st: &mut SshUi) -> Option<SshQuestion> {
    st.serial += 1;
    st.input.zeroize();
    st.queue.pop_front()
}

fn render_picker(t: &mut Tabular, ctx: &egui::Context) {
    if !t.terminal.ssh.picker_open {
        return;
    }
    let mut picked: Option<SshLaunch> = None;
    let mut manage = false;
    let profiles = &t.profiles.ssh;
    style::render_modal_backdrop(ctx, "ssh_picker", true);
    let id = egui::Id::new("ssh_session_picker");
    let closed = window(ctx, id, "New SSH session", |ui| {
        if profiles.is_empty() {
            ui.label(muted(
                ui,
                "No SSH profiles yet. Add the machine you want to connect to first.",
            ));
        }
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for p in profiles {
                    let Some(id) = p.id else { continue };
                    ui.horizontal(|ui| {
                        if ui
                            .button(format!("{} {}", i::ICON_TERMINAL.codepoint, p.name))
                            .clicked()
                        {
                            picked = Some(SshLaunch {
                                profile_id: id,
                                command: None,
                                title: p.name.clone(),
                                conn: None,
                            });
                        }
                        ui.label(muted(ui, format!("{}@{}:{}", p.username, p.host, p.port)));
                    });
                }
            });
        ui.add_space(tokens::SPACE_MD);
        manage = ui.button("Manage SSH Profiles…").clicked();
    });
    if closed || picked.is_some() || manage {
        t.terminal.ssh.picker_open = false;
    }
    if manage {
        profiles_ui::open_window(t);
    }
    if let Some(launch) = picked {
        // Kegagalan sudah ditampilkan di tab dan toast.
        let _ = terminal_ui::open_ssh(t, launch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn frame(t: &mut Tabular) {
        let ctx = egui::Context::default();
        egui_icons::initialize(&ctx);
        let mut out = ctx.run_ui(Default::default(), |ui| render(t, ui.ctx()));
        out.textures_delta.clear();
    }

    #[test]
    fn questions_queue_until_answered_and_drop_when_abandoned() {
        let mut t = Tabular::new();
        let ask = asker(&t);
        let (reply, mut first) = oneshot::channel();
        ask(SshQuestion::HostKey {
            host: "dev".into(),
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:x".into(),
            reply,
        });
        let (reply, second) = oneshot::channel();
        ask(SshQuestion::Passphrase {
            host: "dev".into(),
            retry: false,
            reply,
        });
        frame(&mut t);
        assert_eq!(t.terminal.ssh.queue.len(), 2);
        assert!(first.try_recv().is_err(), "belum dijawab");
        // Tugas kedua dibatalkan: pertanyaannya hilang setelah yang pertama.
        drop(second);
        drop(next_question(&mut t.terminal.ssh));
        frame(&mut t);
        assert!(t.terminal.ssh.queue.is_empty());
    }
}
