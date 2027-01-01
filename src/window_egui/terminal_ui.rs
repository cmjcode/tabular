//! Panel terminal di bawah editor: satu atau lebih sesi per project. Di desktop
//! shell lokal di folder repository project, dan di semua platform sesi SSH
//! (`ssh_ui`).
//!
//! Proses dan parser ada di `crate::terminal` (headless). Panel ini melukis
//! layar `vt100` baris per baris, meneruskan input keyboard selama fokus,
//! dan meminta repaint saat thread pembaca menerima output.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::ssh_ui::{self, SshLaunch, SshUi};
use super::style::{self, Tone, tokens};
use crate::terminal::keys::{self, Mods, TermKey};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::terminal::launch::{self, LaunchInputs};
use crate::terminal::screen::{self, Palette, Selection};
use crate::terminal::session::{SessionStatus, TerminalSession};

/// Tinggi panel bawaan (pixel).
pub const DEFAULT_HEIGHT: f32 = 260.0;
const MIN_HEIGHT: f32 = 120.0;
/// Ukuran grid awal sebelum panel pernah dilukis.
const INITIAL_SIZE: (u16, u16) = (24, 80);
/// Baris yang digulir per "notch" roda mouse di layar alternatif.
const WHEEL_LINES: usize = 3;
/// Selang pemeriksaan status sesi saat panel tersembunyi.
const HIDDEN_POLL: Duration = Duration::from_secs(1);
/// Tanpa shell lokal; input lewat keyboard layar dan sentuhan.
const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));
/// Panjang judul tab di header sebelum dipotong.
const TAB_TITLE_CHARS: usize = 32;

/// Cara memulai sebuah sesi; Restart/Reconnect menjalankannya lagi.
#[derive(Clone)]
pub(crate) enum Launch {
    /// Program siap pakai (mis. `ssh` dari Files browser, Wave 7I).
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    Local(crate::terminal::LaunchSpec),
    Ssh(SshLaunch),
}

/// Satu sesi di panel.
pub struct TermTab {
    pub id: u64,
    pub project_id: Option<String>,
    pub session: Option<TerminalSession>,
    pub title: String,
    /// Baris scrollback yang sedang dilihat (0 = layar sekarang).
    pub scroll: usize,
    pub selection: Option<Selection>,
    /// Galat saat memulai shell (sesi `None`).
    pub error: Option<String>,
    /// `None` = shell project biasa.
    pub(crate) launch: Option<Launch>,
    drag_anchor: Option<(u16, u16)>,
    wheel_acc: f32,
    /// `output_seq` sesi saat pilihan dibuat; output baru membuang pilihan
    /// karena koordinatnya relatif terhadap layar.
    sel_seq: u64,
}

impl TermTab {
    fn new(
        id: u64,
        project_id: Option<String>,
        session: Option<TerminalSession>,
        title: String,
        error: Option<String>,
        launch: Option<Launch>,
    ) -> Self {
        TermTab {
            id,
            project_id,
            session,
            title,
            scroll: 0,
            selection: None,
            error,
            launch,
            drag_anchor: None,
            wheel_acc: 0.0,
            sel_seq: 0,
        }
    }
}

#[derive(Default)]
pub struct TerminalUi {
    pub visible: bool,
    pub height: f32,
    pub tabs: Vec<TermTab>,
    pub active: Option<u64>,
    pub has_focus: bool,
    pub(crate) last_size: (u16, u16),
    next_id: u64,
    /// Konteks egui untuk repaint dari thread pembaca; dibaca saat output
    /// tiba, jadi sesi yang dibuat sebelum frame pertama tetap ter-repaint.
    ctx: Arc<OnceLock<egui::Context>>,
    /// Event keyboard yang diambil di awal frame selama terminal fokus.
    captured: Vec<egui::Event>,
    captured_mods: egui::Modifiers,
    /// Panel baru dibuka / sesi baru: fokus keyboard pindah ke terminal.
    pub(crate) focus_requested: bool,
    /// Id widget terminal terakhir, untuk melepas fokus saat disembunyikan.
    widget_id: Option<egui::Id>,
    last_hidden_poll: Option<Instant>,
    /// Tes: ganti shell (program, argumen) supaya tidak menjalankan login shell user.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub(crate) shell_override: Option<(String, Vec<String>)>,
    pub(crate) ssh: SshUi,
    /// Ctrl dari baris tombol sentuh, berlaku untuk satu tombol berikutnya.
    ctrl_sticky: bool,
}

impl TerminalUi {
    pub fn new() -> Self {
        Self {
            height: DEFAULT_HEIGHT,
            ..Default::default()
        }
    }

    /// Simpan konteks egui (dipanggil di awal setiap frame; hanya yang
    /// pertama tersimpan).
    pub fn set_ctx(&self, ctx: &egui::Context) {
        let _ = self.ctx.set(ctx.clone());
    }

    pub(crate) fn ctx_slot(&self) -> Arc<OnceLock<egui::Context>> {
        Arc::clone(&self.ctx)
    }

    fn hide(&mut self) {
        self.visible = false;
        self.has_focus = false;
        self.focus_requested = false;
    }
}

/// Callback output sesi: konteks dibaca saat dipanggil, bukan saat sesi dibuat.
fn repaint_hook(slot: Arc<OnceLock<egui::Context>>) -> Box<dyn Fn() + Send> {
    Box::new(move || {
        if let Some(ctx) = slot.get() {
            ctx.request_repaint();
        }
    })
}

/// Apakah `ev` milik terminal yang sedang fokus. Tombol Cmd di macOS tetap
/// milik aplikasi; `global` = event terikat ke Quick Open / Toggle Terminal.
pub(crate) fn takes_event(ev: &egui::Event, is_mac: bool, global: bool) -> bool {
    match ev {
        egui::Event::Text(_)
        | egui::Event::Ime(_)
        | egui::Event::Paste(_)
        | egui::Event::Copy
        | egui::Event::Cut => true,
        egui::Event::Key { modifiers, .. } => !(global || (is_mac && modifiers.mac_cmd)),
        _ => false,
    }
}

/// Ambil event keyboard milik terminal di awal frame, sebelum handler
/// global mana pun (Esc, Alt menu bar, grid, editor) membacanya (C2).
/// Dipakai `body()` saat terminal dilukis di frame yang sama.
pub fn capture_input(t: &mut Tabular, ctx: &egui::Context) {
    t.terminal.captured.clear();
    if !(t.terminal.visible && t.terminal.has_focus) {
        return;
    }
    let is_mac = cfg!(target_os = "macos");
    let keymap = &t.keymap;
    let mut taken = Vec::new();
    let mods = ctx.input_mut(|i| {
        i.events.retain(|ev| {
            let global = [
                crate::keymap::Action::QuickOpen,
                crate::keymap::Action::ToggleTerminal,
            ]
            .into_iter()
            .any(|a| crate::keymap::event_is_bound(keymap, a, ev));
            if takes_event(ev, is_mac, global) {
                taken.push(ev.clone());
                false
            } else {
                true
            }
        });
        i.modifiers
    });
    t.terminal.captured = taken;
    t.terminal.captured_mods = mods;
}

/// Hasil Copy (Cmd+C, atau Ctrl+C di Windows/Linux).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyAction {
    Copy(Selection),
    Interrupt,
    Nothing,
}

/// Di Windows/Linux pilihan dilepas setelah disalin, jadi Ctrl+C berikutnya
/// kembali menginterupsi shell.
pub(crate) fn copy_action(selection: &mut Option<Selection>, is_mac: bool) -> CopyAction {
    let sel = if is_mac { *selection } else { selection.take() };
    match sel {
        Some(sel) => CopyAction::Copy(sel),
        None if !is_mac => CopyAction::Interrupt,
        None => CopyAction::Nothing,
    }
}

/// Potong judul panjang dengan "..." (ASCII; aman untuk semua font).
pub(crate) fn elide_title(title: &str, max_chars: usize) -> String {
    if title.chars().count() <= max_chars {
        return title.to_string();
    }
    let mut out: String = title.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// Status sesi diperiksa paling sering sekali per detik saat panel tersembunyi.
pub(crate) fn should_poll_hidden(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|t| now.duration_since(t) >= HIDDEN_POLL)
}

/// Input terminal dari satu event egui.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TermInput {
    Bytes(Vec<u8>),
    Paste(String),
    Copy,
}

/// Ukuran grid (baris, kolom) yang muat di `avail`; minimal 2 x 10.
pub(crate) fn grid_size(avail: egui::Vec2, cell: egui::Vec2) -> (u16, u16) {
    let fit = |len: f32, step: f32, min: u16| -> u16 {
        if step <= 0.0 || !len.is_finite() {
            return min;
        }
        let n = (len / step).floor();
        if n.is_finite() && n >= f32::from(min) {
            n.min(f32::from(u16::MAX)) as u16
        } else {
            min
        }
    };
    (fit(avail.y, cell.y, 2), fit(avail.x, cell.x, 10))
}

fn term_key(key: egui::Key) -> Option<TermKey> {
    use egui::Key as K;
    Some(match key {
        K::Enter => TermKey::Enter,
        K::Backspace => TermKey::Backspace,
        K::Tab => TermKey::Tab,
        K::Escape => TermKey::Escape,
        K::ArrowUp => TermKey::Up,
        K::ArrowDown => TermKey::Down,
        K::ArrowLeft => TermKey::Left,
        K::ArrowRight => TermKey::Right,
        K::Home => TermKey::Home,
        K::End => TermKey::End,
        K::PageUp => TermKey::PageUp,
        K::PageDown => TermKey::PageDown,
        K::Insert => TermKey::Insert,
        K::Delete => TermKey::Delete,
        K::F1 => TermKey::F(1),
        K::F2 => TermKey::F(2),
        K::F3 => TermKey::F(3),
        K::F4 => TermKey::F(4),
        K::F5 => TermKey::F(5),
        K::F6 => TermKey::F(6),
        K::F7 => TermKey::F(7),
        K::F8 => TermKey::F(8),
        K::F9 => TermKey::F(9),
        K::F10 => TermKey::F(10),
        K::F11 => TermKey::F(11),
        K::F12 => TermKey::F(12),
        K::Space => TermKey::Char(' '),
        K::OpenBracket => TermKey::Char('['),
        K::CloseBracket => TermKey::Char(']'),
        K::Backslash => TermKey::Char('\\'),
        K::Minus => TermKey::Char('-'),
        _ => {
            let name = key.name();
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => {
                    TermKey::Char(c.to_ascii_lowercase())
                }
                _ => return None,
            }
        }
    })
}

/// Terjemahkan satu event egui ke input terminal. `app_cursor` = mode
/// kursor aplikasi dari layar.
pub(crate) fn egui_to_term(ev: &egui::Event, app_cursor: bool) -> Option<TermInput> {
    match ev {
        egui::Event::Text(text) => Some(TermInput::Bytes(text.as_bytes().to_vec())),
        // Dikte dan metode input CJK di iPad; teks yang sedang disusun tidak dikirim.
        egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
            Some(TermInput::Bytes(text.as_bytes().to_vec()))
        }
        egui::Event::Paste(text) => Some(TermInput::Paste(text.clone())),
        egui::Event::Copy => Some(TermInput::Copy),
        // Ctrl+X di Windows/Linux tiba sebagai Cut; Cmd+X di macOS bukan
        // milik shell (Ctrl+X fisik tiba sebagai Key).
        egui::Event::Cut if !cfg!(target_os = "macos") => Some(TermInput::Bytes(vec![0x18])),
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            // Cmd di macOS milik aplikasi (Cmd+W, Cmd+T, ...), bukan shell.
            if modifiers.mac_cmd {
                return None;
            }
            let tk = term_key(*key)?;
            let mods = Mods {
                ctrl: modifiers.ctrl,
                alt: modifiers.alt,
                shift: modifiers.shift,
            };
            // Huruf/angka tanpa Ctrl/Alt datang lewat Event::Text. Ctrl+Alt
            // juga: di Windows itu AltGr, dan karakternya (@, {, ...) tiba
            // sebagai Text. Option+huruf di macOS mengetik karakter khusus
            // (seperti Terminal.app), jadi juga lewat Text.
            let mac = cfg!(target_os = "macos");
            if matches!(tk, TermKey::Char(_)) && (mods.ctrl == mods.alt || (mac && mods.alt)) {
                return None;
            }
            keys::encode_key(tk, mods, app_cursor).map(TermInput::Bytes)
        }
        _ => None,
    }
}

fn active_project_id(t: &Tabular) -> Option<String> {
    super::project_ui::active(t).map(|p| p.id.clone())
}

/// Id sesi milik project aktif, urut seperti dibuat.
fn visible_ids(t: &Tabular) -> Vec<u64> {
    let pid = active_project_id(t);
    t.terminal
        .tabs
        .iter()
        .filter(|tab| tab.project_id == pid)
        .map(|tab| tab.id)
        .collect()
}

/// Buka/tutup panel; saat dibuka dan project aktif belum punya sesi, buat satu.
pub fn toggle(t: &mut Tabular) {
    if t.terminal.visible {
        t.terminal.hide();
        return;
    }
    t.terminal.visible = true;
    t.terminal.focus_requested = true;
    let ids = visible_ids(t);
    if ids.is_empty() {
        new_session(t);
    } else if !t.terminal.active.is_some_and(|a| ids.contains(&a)) {
        t.terminal.active = ids.last().copied();
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn launch_inputs_spec(t: &mut Tabular) -> (Option<String>, crate::terminal::LaunchSpec) {
    super::project_ui::ensure_loaded(t);
    let project = super::project_ui::active(t).map(|p| (p.id.clone(), p.name.clone()));
    if project.is_some() && !t.git.repos_loaded {
        super::git_jobs::reload_repos(t);
    }
    let repo_paths: Vec<std::path::PathBuf> = match &project {
        Some((id, _)) => t
            .git
            .repos
            .iter()
            .filter(|r| r.in_project(id))
            .filter_map(|r| r.path.clone())
            .collect(),
        None => Vec::new(),
    };
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let shell_env = if cfg!(windows) {
        std::env::var("COMSPEC").ok()
    } else {
        std::env::var("SHELL").ok()
    };
    let inputs = LaunchInputs {
        project_name: project.as_ref().map(|(_, n)| n.as_str()),
        repo_paths: &repo_paths,
        home: dirs::home_dir(),
        shell_env,
        exe_dir,
        data_dir: crate::config::get_data_dir(),
        path_env: std::env::var("PATH").ok(),
    };
    let mut spec = launch::launch_spec(&inputs);
    if let Some((program, args)) = &t.terminal.shell_override {
        spec.program = program.clone();
        spec.args = args.clone();
    }
    (project.map(|(id, _)| id), spec)
}

/// Jalankan `launch`. Kegagalan sesi SSH (host, login) muncul belakangan
/// sebagai akhir sesi, bukan di sini.
fn start(t: &Tabular, launch: &Launch) -> Result<TerminalSession, String> {
    let (rows, cols) = if t.terminal.last_size == (0, 0) {
        INITIAL_SIZE
    } else {
        t.terminal.last_size
    };
    let on_output = repaint_hook(Arc::clone(&t.terminal.ctx));
    match launch {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        Launch::Local(spec) => TerminalSession::spawn(spec, rows, cols, on_output),
        Launch::Ssh(ssh) => {
            let conn = ssh_ui::connect_future(t, ssh);
            TerminalSession::with_backend(rows, cols, on_output, |feed, rows, cols| {
                feed.feed(format!("Connecting to {}...\r\n", ssh.title).as_bytes());
                let command = ssh.command.clone();
                Ok(crate::ssh_client::spawn_terminal(
                    conn, command, rows, cols, feed,
                ))
            })
        }
    }
    .map_err(|e| e.to_string())
}

/// Tambah tab untuk `launch` dan pindah ke sana. Kegagalan mulai tampil di tab
/// dan toast, dan dikembalikan ke pemanggil. `keep` = Restart memakai `launch`
/// yang sama (selain itu shell project dihitung ulang).
fn add_tab(
    t: &mut Tabular,
    project_id: Option<String>,
    title: String,
    launch: Launch,
    keep: bool,
) -> Result<(), String> {
    let (session, error) = match start(t, &launch) {
        Ok(s) => (Some(s), None),
        Err(e) => {
            log::warn!("[TERMINAL] {e}");
            t.toasts.error(e.clone());
            (None, Some(e))
        }
    };
    t.terminal.next_id += 1;
    let id = t.terminal.next_id;
    t.terminal.tabs.push(TermTab::new(
        id,
        project_id,
        session,
        title,
        error.clone(),
        keep.then_some(launch),
    ));
    t.terminal.active = Some(id);
    t.terminal.visible = true;
    t.terminal.focus_requested = true;
    error.map_or(Ok(()), Err)
}

/// Sesi baru di folder repository project aktif (atau home).
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn new_session(t: &mut Tabular) {
    let (project_id, spec) = launch_inputs_spec(t);
    let title = spec.title.clone();
    // Kegagalan sudah ditampilkan `add_tab`.
    let _ = add_tab(t, project_id, title, Launch::Local(spec), false);
}

/// iPad/Android tidak punya shell lokal: sesi baru selalu lewat SSH.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn new_session(t: &mut Tabular) {
    ssh_ui::open_picker(t);
}

/// Sesi baru dari `spec` yang sudah jadi (mis. `ssh user@host` dari Files
/// browser), milik project aktif. Restart menjalankan `spec` yang sama.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn open_launch(t: &mut Tabular, spec: crate::terminal::LaunchSpec) -> Result<(), String> {
    let project_id = active_project_id(t);
    let title = spec.title.clone();
    add_tab(t, project_id, title, Launch::Local(spec), true)
}

/// Sesi SSH baru, milik project aktif. Sambungan dibuat di latar.
pub(crate) fn open_ssh(t: &mut Tabular, launch: SshLaunch) -> Result<(), String> {
    let project_id = active_project_id(t);
    let title = launch.title.clone();
    add_tab(t, project_id, title, Launch::Ssh(launch), true)
}

/// Cara menjalankan ulang tab `id`, dengan judulnya.
fn relaunch_spec(t: &mut Tabular, id: u64) -> Option<(Launch, String)> {
    let tab = t.terminal.tabs.iter().find(|tab| tab.id == id)?;
    match &tab.launch {
        Some(launch) => Some((launch.clone(), tab.title.clone())),
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        None => {
            let spec = launch_inputs_spec(t).1;
            let title = spec.title.clone();
            Some((Launch::Local(spec), title))
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        None => None,
    }
}

/// Mulai ulang sesi `id` (setelah keluar, terputus, atau gagal mulai).
fn restart(t: &mut Tabular, id: u64) {
    let Some((launch, title)) = relaunch_spec(t, id) else {
        return;
    };
    let result = start(t, &launch);
    let Some(tab) = t.terminal.tabs.iter_mut().find(|tab| tab.id == id) else {
        return;
    };
    match result {
        Ok(s) => {
            tab.session = Some(s);
            tab.error = None;
            tab.title = title;
            tab.scroll = 0;
            tab.selection = None;
            t.terminal.focus_requested = true;
        }
        Err(e) => {
            tab.error = Some(e.clone());
            t.toasts.error(e);
        }
    }
}

/// Tutup sesi `id`; proses shell dimatikan lewat `Drop`.
fn close_session(t: &mut Tabular, id: u64) {
    t.terminal.tabs.retain(|tab| tab.id != id);
    if t.terminal.active == Some(id) {
        t.terminal.active = visible_ids(t).last().copied();
    }
}

fn color(c: screen::Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(c.0, c.1, c.2)
}

/// Aksi dari header panel, dijalankan setelah UI selesai dipinjam.
enum PanelAction {
    Select(u64),
    New,
    Kill(u64),
    Hide,
    Restart(u64),
}

pub fn render_panel(t: &mut Tabular, root_ui: &mut egui::Ui) {
    let ctx = root_ui.ctx().clone();
    t.terminal.set_ctx(&ctx);
    if !t.terminal.visible {
        t.terminal.has_focus = false;
        t.terminal.captured.clear();
        // Fokus keyboard dikembalikan ke aplikasi saat panel disembunyikan.
        if let Some(id) = t.terminal.widget_id
            && ctx.memory(|m| m.has_focus(id))
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        // Sesi tersembunyi tidak meminta repaint; statusnya tetap dipanen.
        let now = Instant::now();
        let poll = should_poll_hidden(t.terminal.last_hidden_poll, now);
        if poll {
            t.terminal.last_hidden_poll = Some(now);
        }
        for tab in t.terminal.tabs.iter_mut() {
            if let Some(s) = tab.session.as_mut() {
                s.set_watched(false);
                if poll {
                    s.poll_status();
                }
            }
        }
        return;
    }
    if t.terminal.height < MIN_HEIGHT {
        t.terminal.height = DEFAULT_HEIGHT;
    }
    let ids = visible_ids(t);
    if !t.terminal.active.is_some_and(|a| ids.contains(&a)) {
        t.terminal.active = ids.last().copied();
    }
    // Status proses diperbarui sebelum dilukis (try_wait, tidak memblok);
    // hanya sesi yang terlihat meminta repaint saat ada output.
    let active = t.terminal.active;
    for tab in t.terminal.tabs.iter_mut() {
        if let Some(s) = tab.session.as_mut() {
            s.poll_status();
            s.set_watched(Some(tab.id) == active);
        }
    }
    let mut actions = Vec::new();
    let mut focus = false;
    let mut copied = false;
    let palette = if ctx.global_style().visuals.dark_mode {
        Palette::dark()
    } else {
        Palette::light()
    };
    let max_height = (ctx.content_rect().height() * 0.8).max(MIN_HEIGHT + 1.0);
    #[cfg(target_os = "ios")]
    if t.terminal.has_focus {
        // Keyboard layar menutupi bagian bawah jendela; tinggi berubah tanpa
        // event, jadi diperiksa beberapa kali per detik selama fokus.
        ctx.request_repaint_after(Duration::from_millis(250));
        let covered = crate::platform_ios_dialogs::keyboard_height() / ctx.zoom_factor();
        if covered > 0.0 {
            egui::Panel::bottom("terminal_keyboard_space")
                .resizable(false)
                .frame(egui::Frame::NONE)
                .exact_size(covered)
                .show(root_ui, |_| {});
        }
    }
    let panel = egui::Panel::bottom("terminal_panel")
        .resizable(true)
        .default_size(t.terminal.height)
        .min_size(MIN_HEIGHT)
        .max_size(max_height)
        .show(root_ui, |ui| {
            header(t, ui, &ids, &mut actions);
            if MOBILE && active.is_some() {
                accessory_bar(ui, &mut t.terminal);
            }
            let term = &mut t.terminal;
            let Some(tab) = active.and_then(|a| term.tabs.iter_mut().find(|tab| tab.id == a))
            else {
                ui.add_space(tokens::SPACE_XL);
                style::empty_state(
                    ui,
                    icons::ICON_TERMINAL.codepoint,
                    "No terminal for this project",
                    if MOBILE {
                        "Connect to another machine over SSH."
                    } else {
                        "Open one in the project's repository folder."
                    },
                );
                ui.vertical_centered(|ui| {
                    let label = if MOBILE {
                        "New SSH Session…"
                    } else {
                        "New terminal"
                    };
                    if ui.button(label).clicked() {
                        actions.push(PanelAction::New);
                    }
                });
                return;
            };
            let mut ctl = BodyCtl {
                events: std::mem::take(&mut term.captured),
                mods: term.captured_mods,
                focus_requested: std::mem::take(&mut term.focus_requested),
                widget_id: None,
                ctrl_sticky: term.ctrl_sticky,
            };
            let (f, c, size) = body(ui, tab, &palette, &mut actions, &mut ctl);
            focus = f;
            copied = c;
            term.widget_id = ctl.widget_id;
            term.ctrl_sticky = ctl.ctrl_sticky;
            if let Some(size) = size {
                term.last_size = size;
            }
        });
    let h = panel.response.rect.height();
    if h >= MIN_HEIGHT && (h - t.terminal.height).abs() > 1.0 {
        t.terminal.height = h;
    }
    t.terminal.has_focus = focus;
    if focus {
        // Panah tidak boleh ikut menggeser sel grid hasil query.
        t.table_recently_clicked = false;
    }
    if copied {
        t.toasts.success("Copied to the clipboard");
    }
    for action in actions {
        match action {
            PanelAction::Select(id) => t.terminal.active = Some(id),
            PanelAction::New => new_session(t),
            PanelAction::Kill(id) => close_session(t, id),
            PanelAction::Hide => t.terminal.hide(),
            PanelAction::Restart(id) => restart(t, id),
        }
    }
}

fn header(t: &Tabular, ui: &mut egui::Ui, ids: &[u64], actions: &mut Vec<PanelAction>) {
    // Tombol dulu (kanan), lalu tab di sisa ruang dengan gulir horizontal,
    // supaya judul panjang tidak pernah mendorong tombol keluar panel.
    // Tinggi baris dibatasi: layout kanan-ke-kiri tanpa batas memakai seluruh
    // tinggi panel dan area terminal tidak mendapat ruang.
    let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    {
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = tokens::SPACE_XS;
                if style::ai_icon_button(ui, icons::ICON_CLOSE.codepoint, "Hide panel").clicked() {
                    actions.push(PanelAction::Hide);
                }
                if let Some(active) = t.terminal.active
                    && style::ai_icon_button(ui, icons::ICON_DELETE.codepoint, "Kill terminal")
                        .clicked()
                {
                    actions.push(PanelAction::Kill(active));
                }
                if style::ai_icon_button(ui, icons::ICON_ADD.codepoint, "New terminal").clicked() {
                    actions.push(PanelAction::New);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt("terminal_tabs")
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for id in ids {
                                    let Some(tab) =
                                        t.terminal.tabs.iter().find(|tab| tab.id == *id)
                                    else {
                                        continue;
                                    };
                                    let program_title =
                                        tab.session.as_ref().map(|s| s.title()).unwrap_or_default();
                                    let title = if program_title.trim().is_empty() {
                                        tab.title.as_str()
                                    } else {
                                        program_title.as_str()
                                    };
                                    let text = egui::RichText::new(format!(
                                        "{} {}",
                                        icons::ICON_TERMINAL.codepoint,
                                        elide_title(title, TAB_TITLE_CHARS)
                                    ))
                                    .size(tokens::TEXT_SMALL);
                                    let resp =
                                        ui.selectable_label(t.terminal.active == Some(*id), text);
                                    if resp.clicked() {
                                        actions.push(PanelAction::Select(*id));
                                    }
                                }
                            });
                        });
                });
            },
        );
    }
}

/// Input dan status fokus yang diteruskan `render_panel` ke `body`.
struct BodyCtl {
    events: Vec<egui::Event>,
    mods: egui::Modifiers,
    focus_requested: bool,
    widget_id: Option<egui::Id>,
    ctrl_sticky: bool,
}

/// Tombol yang tidak ada di keyboard layar.
fn accessory_bar(ui: &mut egui::Ui, term: &mut TerminalUi) {
    let Some(tab) = term.tabs.iter_mut().find(|tab| Some(tab.id) == term.active) else {
        return;
    };
    let Some(session) = tab.session.as_ref() else {
        return;
    };
    let (app_cursor, bracketed) =
        session.with_screen(|s| (s.application_cursor(), s.bracketed_paste()));
    let mut out: Vec<u8> = Vec::new();
    let mut used = false;
    ui.horizontal(|ui| {
        let keys = [
            ("Esc", TermKey::Escape),
            ("Tab", TermKey::Tab),
            (icons::ICON_ARROW_BACK.codepoint, TermKey::Left),
            (icons::ICON_ARROW_DOWNWARD.codepoint, TermKey::Down),
            (icons::ICON_ARROW_UPWARD.codepoint, TermKey::Up),
            (icons::ICON_ARROW_FORWARD.codepoint, TermKey::Right),
            ("|", TermKey::Char('|')),
            ("/", TermKey::Char('/')),
            ("-", TermKey::Char('-')),
            ("~", TermKey::Char('~')),
        ];
        if ui
            .selectable_label(term.ctrl_sticky, "Ctrl")
            .on_hover_text("Applies to the next key")
            .clicked()
        {
            term.ctrl_sticky = !term.ctrl_sticky;
            used = true;
        }
        for (label, key) in keys {
            if ui.button(label).clicked() {
                used = true;
                let input = match key {
                    TermKey::Char(c) => Some(c.to_string().into_bytes()),
                    _ => keys::encode_key(key, Mods::default(), app_cursor),
                };
                if let Some(bytes) = input {
                    out.extend(with_sticky_ctrl(&mut term.ctrl_sticky, bytes));
                }
            }
        }
        if ui.button("Paste").clicked() {
            used = true;
            match system_clipboard_text() {
                Some(text) => out.extend(keys::encode_paste(&text, bracketed)),
                None => ui
                    .ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste),
            }
        }
    });
    if !out.is_empty() {
        session.write(out);
    }
    // Menekan tombol tidak boleh menutup keyboard layar.
    term.focus_requested |= used;
}

/// Terapkan Ctrl lengket ke satu karakter berikutnya; tombol apa pun melepasnya.
fn with_sticky_ctrl(sticky: &mut bool, bytes: Vec<u8>) -> Vec<u8> {
    if !std::mem::take(sticky) {
        return bytes;
    }
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    match bytes.as_slice() {
        [b] if b.is_ascii_graphic() || *b == b' ' => {
            let key = TermKey::Char(char::from(b.to_ascii_lowercase()));
            keys::encode_key(key, ctrl, false).unwrap_or(bytes)
        }
        _ => bytes,
    }
}

/// Clipboard sistem bila egui tidak terhubung ke sana (iOS).
fn system_clipboard_text() -> Option<String> {
    #[cfg(target_os = "ios")]
    return crate::platform_ios_dialogs::pasteboard_text();
    #[cfg(not(target_os = "ios"))]
    None
}

fn copy_text(ctx: &egui::Context, text: String) {
    #[cfg(target_os = "ios")]
    crate::platform_ios_dialogs::set_pasteboard_text(&text);
    ctx.copy_text(text);
}

/// Lukis satu sesi dan proses inputnya. Mengembalikan (fokus, disalin, ukuran grid).
fn body(
    ui: &mut egui::Ui,
    tab: &mut TermTab,
    palette: &Palette,
    actions: &mut Vec<PanelAction>,
    ctl: &mut BodyCtl,
) -> (bool, bool, Option<(u16, u16)>) {
    let font_id = egui::FontId::new(tokens::TEXT_BODY, egui::FontFamily::Monospace);
    let (cell_w, cell_h) = ui.fonts_mut(|f| (f.glyph_width(&font_id, 'M'), f.row_height(&font_id)));
    let cell = egui::vec2(cell_w.max(1.0), cell_h.max(1.0));
    let avail = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, color(palette.bg));
    let size = grid_size(rect.size(), cell);
    let mut copied = false;

    let restart_label = match &tab.launch {
        Some(Launch::Ssh(_)) => "Reconnect",
        _ => "Restart",
    };
    let Some(session) = tab.session.as_mut() else {
        let msg = tab
            .error
            .clone()
            .unwrap_or_else(|| "The terminal is not running".into());
        exited_overlay(ui, rect, &msg, restart_label, tab.id, actions);
        return (false, false, Some(size));
    };
    // Output yang tiba setelah ini meminta repaint baru (lihat notify_output).
    session.begin_paint();
    session.resize(size.0, size.1);
    let status = *session.poll_status();
    let id = response.id;
    ctl.widget_id = Some(id);
    if response.clicked() || response.drag_started() || ctl.focus_requested {
        response.request_focus();
    }
    let seq = session.output_seq();
    if tab.selection.is_some() && tab.drag_anchor.is_none() && seq != tab.sel_seq {
        tab.selection = None;
    }
    let focused = response.has_focus() && status == SessionStatus::Running;
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
        if MOBILE {
            // Meminta IME = memunculkan keyboard layar.
            ui.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Terminal,
                    rect,
                    cursor_rect: rect,
                    should_interrupt_composition: false,
                });
            });
        }
    }

    // Posisi pointer → sel (baris, kolom) di layar.
    let to_cell = |pos: egui::Pos2| -> (u16, u16) {
        let rel = pos - rect.min;
        let r = (rel.y / cell.y).floor().clamp(0.0, f32::from(size.0 - 1)) as u16;
        let c = (rel.x / cell.x).floor().clamp(0.0, f32::from(size.1 - 1)) as u16;
        (r, c)
    };
    // Sentuhan: geser = gulir, ketuk dua kali = pilih kata.
    if response.drag_started() && !MOBILE {
        tab.drag_anchor = response.interact_pointer_pos().map(to_cell);
        tab.selection = None;
    }
    if response.dragged()
        && let (Some(anchor), Some(pos)) = (tab.drag_anchor, response.interact_pointer_pos())
    {
        tab.selection = Some(Selection::new(anchor, to_cell(pos)));
        tab.sel_seq = seq;
    }
    if response.drag_stopped() {
        tab.drag_anchor = None;
    }
    if response.double_clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let (r, c) = to_cell(pos);
        tab.selection = session.with_screen(|s| word_at(s, r, c));
        tab.sel_seq = seq;
    } else if response.clicked() {
        tab.selection = None;
    }

    // Roda mouse: scrollback, atau panah di layar alternatif (less, vim).
    if response.hovered() || response.dragged() {
        let dy = if MOBILE && response.dragged() {
            response.drag_delta().y
        } else {
            ui.input(|i| i.smooth_scroll_delta.y)
        };
        if dy != 0.0 {
            tab.wheel_acc += dy / cell.y;
            let lines = tab.wheel_acc.trunc();
            tab.wheel_acc -= lines;
            let n = lines.abs() as usize;
            if n > 0 {
                let alt = session.with_screen(|s| s.alternate_screen());
                if alt {
                    let key = if lines > 0.0 {
                        TermKey::Up
                    } else {
                        TermKey::Down
                    };
                    let app = session.with_screen(|s| s.application_cursor());
                    if let Some(bytes) = keys::encode_key(key, Mods::default(), app) {
                        session.write(bytes.repeat(n.min(WHEEL_LINES * 4)));
                    }
                } else {
                    // Pilihan memakai koordinat layar; layar bergeser.
                    tab.selection = None;
                    tab.scroll = if lines > 0.0 {
                        tab.scroll.saturating_add(n)
                    } else {
                        tab.scroll.saturating_sub(n)
                    };
                    session.set_scrollback(tab.scroll);
                    tab.scroll = session.with_screen(|s| s.scrollback());
                }
            }
        }
    }

    // Keyboard: event sudah diambil dari antrean di awal frame
    // (`capture_input`), jadi tidak ada handler lain yang melihatnya.
    let events = std::mem::take(&mut ctl.events);
    if focused && !events.is_empty() {
        let (app_cursor, bracketed) =
            session.with_screen(|s| (s.application_cursor(), s.bracketed_paste()));
        let mut out: Vec<u8> = Vec::new();
        let mut copy = false;
        // Text yang ikut Ctrl (atau Alt di Windows/Linux) dibuang karena Key
        // membawanya; AltGr (Ctrl+Alt) tetap lewat Text.
        let m = ctl.mods;
        let ctrl_held =
            !m.mac_cmd && ((m.ctrl && !m.alt) || (m.alt && !m.ctrl && !cfg!(target_os = "macos")));
        for ev in &events {
            if ctrl_held && matches!(ev, egui::Event::Text(_)) {
                continue;
            }
            match egui_to_term(ev, app_cursor) {
                Some(TermInput::Bytes(b)) => out.extend(with_sticky_ctrl(&mut ctl.ctrl_sticky, b)),
                Some(TermInput::Paste(text)) => out.extend(keys::encode_paste(&text, bracketed)),
                Some(TermInput::Copy) => copy = true,
                None => {}
            }
        }
        if copy {
            match copy_action(&mut tab.selection, cfg!(target_os = "macos")) {
                CopyAction::Copy(sel) => {
                    let text = session.with_screen(|s| screen::selected_text(s, &sel));
                    copy_text(ui.ctx(), text);
                    copied = true;
                }
                CopyAction::Interrupt => out.push(0x03),
                CopyAction::Nothing => {}
            }
        }
        if !out.is_empty() {
            if tab.scroll != 0 {
                tab.scroll = 0;
                session.set_scrollback(0);
            }
            tab.selection = None;
            session.write(out);
        }
    }

    // Lukis layar.
    let view = session.with_screen(|s| screen::view(s, palette));
    // Latar per run dulu, lalu teks; tiap run ditaruh di kolom selnya
    // (glyph non-ASCII bisa lebih lebar/sempit dari sel).
    for (r, row) in view.rows.iter().enumerate() {
        let y = rect.min.y + r as f32 * cell.y;
        for run in &row.runs {
            let x = rect.min.x + f32::from(run.col) * cell.x;
            if let Some(bg) = run.bg {
                let bg_rect = egui::Rect::from_min_size(
                    egui::pos2(x, y),
                    egui::vec2(f32::from(run.width) * cell.x, cell.y),
                );
                painter.rect_filled(bg_rect, 0.0, color(bg));
            }
        }
    }
    if let Some(sel) = &tab.selection {
        let hl = style::tone_color(ui.ctx(), Tone::Info).gamma_multiply(60.0 / 255.0);
        for r in sel.start.0..=sel.end.0.min(size.0.saturating_sub(1)) {
            let from = if r == sel.start.0 { sel.start.1 } else { 0 };
            let to = if r == sel.end.0 {
                sel.end.1
            } else {
                size.1.saturating_sub(1)
            };
            let min = rect.min + egui::vec2(f32::from(from) * cell.x, f32::from(r) * cell.y);
            let max = rect.min + egui::vec2(f32::from(to + 1) * cell.x, f32::from(r + 1) * cell.y);
            painter.rect_filled(egui::Rect::from_min_max(min, max), 0.0, hl);
        }
    }
    for (r, row) in view.rows.iter().enumerate() {
        let y = rect.min.y + r as f32 * cell.y;
        for run in &row.runs {
            if run.text.trim().is_empty() {
                continue;
            }
            let fg = color(run.fg);
            let mut job = egui::text::LayoutJob::default();
            job.append(
                &run.text,
                0.0,
                egui::TextFormat {
                    font_id: font_id.clone(),
                    color: fg,
                    italics: run.italic,
                    underline: if run.underline {
                        egui::Stroke::new(1.0, fg)
                    } else {
                        egui::Stroke::NONE
                    },
                    ..Default::default()
                },
            );
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let x = rect.min.x + f32::from(run.col) * cell.x;
            painter.galley(egui::pos2(x, y), galley, fg);
        }
    }
    if tab.scroll == 0
        && let Some((cr, cc)) = view.cursor
    {
        let min = rect.min + egui::vec2(f32::from(cc) * cell.x, f32::from(cr) * cell.y);
        let cursor = egui::Rect::from_min_size(min, cell);
        let fg = color(palette.fg);
        if focused {
            painter.rect_filled(cursor, 0.0, fg.gamma_multiply(0.6));
        } else {
            painter.rect_stroke(
                cursor,
                0.0,
                egui::Stroke::new(1.0, fg),
                egui::StrokeKind::Inside,
            );
        }
    }

    response.context_menu(|ui| {
        if ui
            .add_enabled(tab.selection.is_some(), egui::Button::new("Copy"))
            .clicked()
        {
            if let Some(sel) = &tab.selection {
                let text = session.with_screen(|s| screen::selected_text(s, sel));
                copy_text(ui.ctx(), text);
                copied = true;
            }
            ui.close();
        }
        if ui.button("Paste").clicked() {
            // Clipboard dibaca oleh egui-winit; hasilnya tiba sebagai
            // Event::Paste di frame berikutnya, saat terminal masih fokus.
            response.request_focus();
            match system_clipboard_text() {
                Some(text) => {
                    let bracketed = session.with_screen(|s| s.bracketed_paste());
                    session.write(keys::encode_paste(&text, bracketed));
                }
                None => ui
                    .ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste),
            }
            ui.close();
        }
        if ui.button("Clear").clicked() {
            // Ctrl+L: shell menggambar ulang layar kosong.
            session.write(vec![0x0c]);
            ui.close();
        }
    });

    let ended = match status {
        SessionStatus::Running => None,
        SessionStatus::Exited(Some(c)) => Some(format!("Process exited with code {c}")),
        SessionStatus::Exited(None) => Some("Process was stopped".to_string()),
        SessionStatus::Disconnected => Some(
            session
                .end_message()
                .unwrap_or_else(|| "Connection lost".to_string()),
        ),
    };
    if let Some(msg) = ended {
        exited_overlay(ui, rect, &msg, restart_label, tab.id, actions);
    }
    (focused, copied, Some(size))
}

/// Pesan akhir sesi dengan tombol Restart/Reconnect di tengah area terminal.
fn exited_overlay(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    msg: &str,
    restart_label: &str,
    id: u64,
    actions: &mut Vec<PanelAction>,
) {
    let ctx = ui.ctx().clone();
    ui.painter_at(rect).rect_filled(
        rect,
        0.0,
        ctx.global_style()
            .visuals
            .extreme_bg_color
            .gamma_multiply(0.7),
    );
    let box_rect =
        egui::Rect::from_center_size(rect.center(), egui::vec2(480.0_f32.min(rect.width()), 72.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(box_rect), |ui| {
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(msg)
                    .size(tokens::TEXT_BODY)
                    .color(style::tone_color(&ctx, Tone::Muted)),
            );
            ui.add_space(tokens::SPACE_SM);
            if ui.button(restart_label).clicked() {
                actions.push(PanelAction::Restart(id));
            }
        });
    });
}

/// Kata di bawah (baris, kolom): `[A-Za-z0-9_./-]+`.
fn word_at(s: &vt100::Screen, row: u16, col: u16) -> Option<Selection> {
    let (_, cols) = s.size();
    let is_word = |c: u16| {
        s.cell(row, c).is_some_and(|cell| {
            cell.contents()
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || "_./-".contains(ch))
        })
    };
    if !is_word(col) {
        return None;
    }
    let mut start = col;
    while start > 0 && is_word(start - 1) {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < cols && is_word(end + 1) {
        end += 1;
    }
    Some(Selection::new((row, start), (row, end)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{
        Action, allowed_while_terminal_focused as keymap_allowed_while_terminal_focused,
    };

    #[test]
    fn grid_size_rounds_down_with_minimum() {
        let cell = egui::vec2(8.0, 16.0);
        assert_eq!(grid_size(egui::vec2(81.0, 33.0), cell), (2, 10));
        assert_eq!(grid_size(egui::vec2(800.0, 320.0), cell), (20, 100));
        assert_eq!(grid_size(egui::vec2(0.0, 0.0), cell), (2, 10));
        assert_eq!(
            grid_size(egui::vec2(100.0, 100.0), egui::vec2(0.0, 0.0)),
            (2, 10)
        );
    }

    #[test]
    fn focused_terminal_keeps_ctrl_letters() {
        assert!(keymap_allowed_while_terminal_focused(Action::QuickOpen));
        assert!(keymap_allowed_while_terminal_focused(
            Action::ToggleTerminal
        ));
        assert!(!keymap_allowed_while_terminal_focused(Action::CloseTab));
        assert!(!keymap_allowed_while_terminal_focused(Action::FindReplace));
        let ctrl = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        };
        assert_eq!(
            egui_to_term(&ctrl(egui::Key::C), false),
            Some(TermInput::Bytes(vec![0x03]))
        );
        assert_eq!(
            egui_to_term(&ctrl(egui::Key::W), false),
            Some(TermInput::Bytes(vec![0x17]))
        );
        // Cmd di macOS tetap milik aplikasi.
        let cmd = egui::Event::Key {
            key: egui::Key::W,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::MAC_CMD,
        };
        assert_eq!(egui_to_term(&cmd, false), None);
        assert_eq!(
            egui_to_term(&egui::Event::Copy, false),
            Some(TermInput::Copy)
        );
        assert_eq!(
            egui_to_term(&egui::Event::Paste("ls\n".into()), false),
            Some(TermInput::Paste("ls\n".into()))
        );
    }

    #[test]
    fn toggle_terminal_shortcut_parses() {
        let s = crate::keymap::Shortcut::parse("Ctrl+Backtick").expect("parse");
        assert!(!s.display().is_empty());
        assert!(
            crate::keymap::ACTIONS
                .iter()
                .any(|a| a.action == Action::ToggleTerminal && a.defaults == ["Ctrl+Backtick"])
        );
    }

    #[test]
    fn text_event_is_utf8() {
        assert_eq!(
            egui_to_term(&egui::Event::Text("é".into()), false),
            Some(TermInput::Bytes(vec![0xc3, 0xa9]))
        );
        // Huruf tanpa Ctrl datang lewat Text, bukan Key.
        let plain = egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(egui_to_term(&plain, false), None);
        // AltGr di Windows = Ctrl+Alt: karakternya tiba sebagai Text.
        let altgr = egui::Event::Key {
            key: egui::Key::Q,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::ALT,
        };
        assert_eq!(egui_to_term(&altgr, false), None);
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn repaint_hook_reads_context_set_later() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let ui = TerminalUi::new();
        // Sesi dibuat sebelum frame pertama: konteks belum ada.
        let hook = repaint_hook(Arc::clone(&ui.ctx));
        hook();
        let ctx = egui::Context::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        ctx.set_request_repaint_callback(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
        });
        ui.set_ctx(&ctx);
        hook();
        assert!(calls.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn escape_in_focused_terminal_never_reaches_app_handlers() {
        let mut t = Tabular::new();
        // Keymap bawaan, bukan keybindings.json milik user di mesin ini.
        t.keymap = crate::keymap::Keymap::default();
        t.terminal.visible = true;
        t.terminal.has_focus = true;
        let ops_before = t.spreadsheet_state.pending_operations.len();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![
                key(egui::Key::Escape, egui::Modifiers::NONE),
                egui::Event::Text("ls".into()),
                key(egui::Key::P, egui::Modifiers::COMMAND),
            ],
            ..Default::default()
        };
        // run_ui bisa menjalankan lebih dari satu pass; hasil dikumpulkan.
        // Event hanya ada di pass pertama, jadi yang diambil dikumpulkan.
        let mut esc_seen = false;
        let mut quick_open_seen = false;
        let mut captured = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            capture_input(&mut t, ui.ctx());
            captured.extend(t.terminal.captured.iter().cloned());
            esc_seen |= ui.input(|i| i.key_pressed(egui::Key::Escape));
            quick_open_seen |= ui.input(|i| i.key_pressed(egui::Key::P));
        });
        out.textures_delta.clear();
        assert!(!esc_seen, "Esc reached the app's handlers");
        // Quick Open (Cmd/Ctrl+P) tetap global.
        assert!(quick_open_seen);
        assert!(captured.iter().any(|e| matches!(
            e,
            egui::Event::Key {
                key: egui::Key::Escape,
                ..
            }
        )));
        assert!(captured.contains(&egui::Event::Text("ls".into())));
        assert_eq!(t.spreadsheet_state.pending_operations.len(), ops_before);
        // Tanpa fokus terminal tidak ada yang diambil.
        t.terminal.has_focus = false;
        let input = egui::RawInput {
            events: vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
            ..Default::default()
        };
        let mut esc_seen = false;
        let mut out = ctx.run_ui(input, |ui| {
            capture_input(&mut t, ui.ctx());
            esc_seen |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        out.textures_delta.clear();
        assert!(esc_seen);
        assert!(t.terminal.captured.is_empty());
    }

    #[test]
    fn mac_cmd_keys_stay_with_the_app() {
        let cmd_w = key(
            egui::Key::W,
            egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND,
        );
        assert!(!takes_event(&cmd_w, true, false));
        // Ctrl fisik di macOS, dan Ctrl di Windows/Linux, milik shell.
        let ctrl_w = key(egui::Key::W, egui::Modifiers::CTRL);
        assert!(takes_event(&ctrl_w, true, false));
        assert!(takes_event(&ctrl_w, false, false));
        // Shortcut global tidak diambil.
        assert!(!takes_event(&ctrl_w, false, true));
        assert!(takes_event(&egui::Event::Paste("x".into()), true, false));
        assert!(!takes_event(&egui::Event::PointerGone, false, false));
    }

    #[test]
    fn copy_clears_selection_so_next_ctrl_c_interrupts() {
        let sel = Selection::new((0, 0), (0, 3));
        let mut current = Some(sel);
        assert_eq!(copy_action(&mut current, false), CopyAction::Copy(sel));
        assert_eq!(current, None);
        assert_eq!(copy_action(&mut current, false), CopyAction::Interrupt);
        // macOS: Cmd+C tidak pernah menginterupsi.
        let mut current = Some(sel);
        assert_eq!(copy_action(&mut current, true), CopyAction::Copy(sel));
        let mut none = None;
        assert_eq!(copy_action(&mut none, true), CopyAction::Nothing);
    }

    #[test]
    fn long_titles_are_elided_in_the_header() {
        assert_eq!(elide_title("zsh", 32), "zsh");
        let long = "x".repeat(100);
        let e = elide_title(&long, 32);
        assert_eq!(e.chars().count(), 32);
        assert!(e.ends_with("..."));
    }

    #[test]
    fn hidden_sessions_are_polled_once_per_second() {
        let now = Instant::now();
        assert!(should_poll_hidden(None, now));
        assert!(!should_poll_hidden(
            Some(now),
            now + Duration::from_millis(500)
        ));
        assert!(should_poll_hidden(
            Some(now),
            now + Duration::from_millis(1000)
        ));
    }

    #[test]
    fn accessory_ctrl_is_sticky_once() {
        let mut sticky = true;
        assert_eq!(with_sticky_ctrl(&mut sticky, b"C".to_vec()), vec![0x03]);
        assert!(!sticky);
        assert_eq!(with_sticky_ctrl(&mut sticky, b"c".to_vec()), b"c".to_vec());
        // Bukan karakter tunggal: dikirim apa adanya, Ctrl tetap dilepas.
        sticky = true;
        assert_eq!(
            with_sticky_ctrl(&mut sticky, b"\x1b[A".to_vec()),
            b"\x1b[A".to_vec()
        );
        assert!(!sticky);
    }

    #[test]
    fn ssh_launch_reconnect_reuses_spec() {
        let mut t = Tabular::new();
        t.db_pool = None;
        let launch = SshLaunch {
            profile_id: 7,
            command: Some("tmux new -A -s x".into()),
            title: "dev box".into(),
            conn: None,
        };
        open_ssh(&mut t, launch).expect("tab");
        let id = t.terminal.active.expect("active");
        for _ in 0..2 {
            let (again, title) = relaunch_spec(&mut t, id).expect("spec");
            assert_eq!(title, "dev box");
            let Launch::Ssh(s) = again else {
                panic!("not SSH");
            };
            assert_eq!(s.profile_id, 7);
            assert_eq!(s.command.as_deref(), Some("tmux new -A -s x"));
            // Gagal tersambung (tanpa database) = terputus dengan alasan.
            let session = t.terminal.tabs[0].session.as_mut().expect("session");
            let end = Instant::now() + Duration::from_secs(5);
            while *session.poll_status() == SessionStatus::Running && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(*session.poll_status(), SessionStatus::Disconnected);
            assert!(session.end_message().expect("reason").contains("database"));
            restart(&mut t, id);
        }
        assert_eq!(t.terminal.tabs.len(), 1);
    }

    #[cfg(unix)]
    fn app_with_projects(names: &[&str]) -> (Tabular, Vec<String>) {
        let mut t = Tabular::new();
        t.projects.loaded = true;
        t.projects.list.clear();
        t.git.repos.clear();
        t.git.repos_loaded = true;
        t.terminal.shell_override = Some(("/bin/sh".into(), Vec::new()));
        let mut ids = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let mut p = crate::project::Project::new(name);
            p.id = format!("term-test-{i}");
            ids.push(p.id.clone());
            t.projects.list.push(p);
        }
        t.projects.ui.active_id = ids.first().cloned();
        (t, ids)
    }

    #[cfg(unix)]
    #[test]
    fn toggle_opens_one_session_for_the_active_project() {
        let _g = crate::terminal::test_lock();
        let (mut t, ids) = app_with_projects(&["Alpha"]);
        toggle(&mut t);
        assert!(t.terminal.visible);
        assert_eq!(t.terminal.tabs.len(), 1);
        toggle(&mut t);
        assert!(!t.terminal.visible);
        assert!(!t.terminal.focus_requested);
        toggle(&mut t);
        assert!(t.terminal.visible);
        assert_eq!(t.terminal.tabs.len(), 1);
        // Membuka panel memindahkan fokus keyboard ke terminal.
        assert!(t.terminal.focus_requested);
        let tab = &t.terminal.tabs[0];
        assert_eq!(tab.project_id.as_deref(), Some(ids[0].as_str()));
        assert!(tab.session.is_some(), "error: {:?}", tab.error);
        assert_eq!(t.terminal.active, Some(tab.id));
    }

    #[cfg(unix)]
    #[test]
    fn sessions_are_scoped_to_the_project() {
        let _g = crate::terminal::test_lock();
        let (mut t, ids) = app_with_projects(&["Alpha", "Beta"]);
        new_session(&mut t);
        let first = t.terminal.tabs[0].id;
        t.projects.ui.active_id = Some(ids[1].clone());
        assert!(visible_ids(&t).is_empty());
        new_session(&mut t);
        let second = t.terminal.tabs[1].id;
        assert_eq!(visible_ids(&t), vec![second]);
        t.projects.ui.active_id = Some(ids[0].clone());
        assert_eq!(visible_ids(&t), vec![first]);
        for tab in t.terminal.tabs.iter_mut() {
            let s = tab.session.as_mut().expect("session");
            assert_eq!(*s.poll_status(), SessionStatus::Running);
        }
        // Tutup sesi = proses dimatikan lewat Drop.
        close_session(&mut t, first);
        assert_eq!(t.terminal.tabs.len(), 1);
    }
}
