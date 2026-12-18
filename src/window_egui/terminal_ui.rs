//! Panel terminal di bawah editor (desktop saja): satu atau lebih sesi shell
//! per project, dibuka di folder repository project.
//!
//! Proses dan parser ada di `crate::terminal` (headless). Panel ini melukis
//! layar `vt100` baris per baris, meneruskan input keyboard selama fokus,
//! dan meminta repaint saat thread pembaca menerima output.

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::style::{self, Tone, tokens};
use crate::terminal::keys::{self, Mods, TermKey};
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
    drag_anchor: Option<(u16, u16)>,
    wheel_acc: f32,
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
    /// Konteks egui untuk repaint dari thread pembaca.
    ctx: Option<egui::Context>,
    /// Tes: ganti shell (program, argumen) supaya tidak menjalankan login shell user.
    pub(crate) shell_override: Option<(String, Vec<String>)>,
}

impl TerminalUi {
    pub fn new() -> Self {
        Self {
            height: DEFAULT_HEIGHT,
            ..Default::default()
        }
    }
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
        t.terminal.visible = false;
        t.terminal.has_focus = false;
        return;
    }
    t.terminal.visible = true;
    let ids = visible_ids(t);
    if ids.is_empty() {
        new_session(t);
    } else if !t.terminal.active.is_some_and(|a| ids.contains(&a)) {
        t.terminal.active = ids.last().copied();
    }
}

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

fn spawn_for(t: &Tabular, spec: &crate::terminal::LaunchSpec) -> Result<TerminalSession, String> {
    let (rows, cols) = if t.terminal.last_size == (0, 0) {
        INITIAL_SIZE
    } else {
        t.terminal.last_size
    };
    let ctx = t.terminal.ctx.clone();
    let on_output: Box<dyn Fn() + Send> = Box::new(move || {
        if let Some(ctx) = &ctx {
            ctx.request_repaint();
        }
    });
    TerminalSession::spawn(spec, rows, cols, on_output).map_err(|e| e.to_string())
}

/// Sesi baru di folder repository project aktif (atau home).
pub fn new_session(t: &mut Tabular) {
    let (project_id, spec) = launch_inputs_spec(t);
    let (session, error) = match spawn_for(t, &spec) {
        Ok(s) => (Some(s), None),
        Err(e) => {
            log::warn!("[TERMINAL] {e}");
            t.toasts.error(e.clone());
            (None, Some(e))
        }
    };
    t.terminal.next_id += 1;
    let id = t.terminal.next_id;
    t.terminal.tabs.push(TermTab {
        id,
        project_id,
        session,
        title: spec.title,
        scroll: 0,
        selection: None,
        error,
        drag_anchor: None,
        wheel_acc: 0.0,
    });
    t.terminal.active = Some(id);
    t.terminal.visible = true;
}

/// Mulai ulang shell sesi `id` (setelah keluar atau gagal mulai).
fn restart(t: &mut Tabular, id: u64) {
    let (_, spec) = launch_inputs_spec(t);
    let result = spawn_for(t, &spec);
    let Some(tab) = t.terminal.tabs.iter_mut().find(|tab| tab.id == id) else {
        return;
    };
    match result {
        Ok(s) => {
            tab.session = Some(s);
            tab.error = None;
            tab.title = spec.title;
            tab.scroll = 0;
            tab.selection = None;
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
    if !t.terminal.visible {
        t.terminal.has_focus = false;
        return;
    }
    let ctx = root_ui.ctx().clone();
    if t.terminal.ctx.is_none() {
        t.terminal.ctx = Some(ctx.clone());
    }
    if t.terminal.height < MIN_HEIGHT {
        t.terminal.height = DEFAULT_HEIGHT;
    }
    let ids = visible_ids(t);
    if !t.terminal.active.is_some_and(|a| ids.contains(&a)) {
        t.terminal.active = ids.last().copied();
    }
    // Status proses diperbarui sebelum dilukis (try_wait, tidak memblok).
    for tab in t.terminal.tabs.iter_mut() {
        if let Some(s) = tab.session.as_mut() {
            s.poll_status();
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
    let panel = egui::Panel::bottom("terminal_panel")
        .resizable(true)
        .default_size(t.terminal.height)
        .min_size(MIN_HEIGHT)
        .max_size(max_height)
        .show(root_ui, |ui| {
            header(t, ui, &ids, &mut actions);
            let active = t.terminal.active;
            let term = &mut t.terminal;
            let Some(tab) = active.and_then(|a| term.tabs.iter_mut().find(|tab| tab.id == a))
            else {
                ui.add_space(tokens::SPACE_XL);
                style::empty_state(
                    ui,
                    icons::ICON_TERMINAL.codepoint,
                    "No terminal for this project",
                    "Open one in the project's repository folder.",
                );
                ui.vertical_centered(|ui| {
                    if ui.button("New terminal").clicked() {
                        actions.push(PanelAction::New);
                    }
                });
                return;
            };
            let (f, c, size) = body(ui, tab, &palette, &mut actions);
            focus = f;
            copied = c;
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
            PanelAction::Hide => {
                t.terminal.visible = false;
                t.terminal.has_focus = false;
            }
            PanelAction::Restart(id) => restart(t, id),
        }
    }
}

fn header(t: &Tabular, ui: &mut egui::Ui, ids: &[u64], actions: &mut Vec<PanelAction>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_XS;
        for id in ids {
            let Some(tab) = t.terminal.tabs.iter().find(|tab| tab.id == *id) else {
                continue;
            };
            let program_title = tab.session.as_ref().map(|s| s.title()).unwrap_or_default();
            let title = if program_title.trim().is_empty() {
                tab.title.as_str()
            } else {
                program_title.as_str()
            };
            let text = egui::RichText::new(format!("{} {}", icons::ICON_TERMINAL.codepoint, title))
                .size(tokens::TEXT_SMALL);
            if ui
                .selectable_label(t.terminal.active == Some(*id), text)
                .clicked()
            {
                actions.push(PanelAction::Select(*id));
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
        });
    });
}

/// Lukis satu sesi dan proses inputnya. Mengembalikan (fokus, disalin, ukuran grid).
fn body(
    ui: &mut egui::Ui,
    tab: &mut TermTab,
    palette: &Palette,
    actions: &mut Vec<PanelAction>,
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

    let Some(session) = tab.session.as_mut() else {
        let msg = tab
            .error
            .clone()
            .unwrap_or_else(|| "The terminal is not running".into());
        exited_overlay(ui, rect, &msg, tab.id, actions);
        return (false, false, Some(size));
    };
    session.resize(size.0, size.1);
    let status = *session.poll_status();
    let id = response.id;
    if response.clicked() || response.drag_started() {
        response.request_focus();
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
    }

    // Posisi pointer → sel (baris, kolom) di layar.
    let to_cell = |pos: egui::Pos2| -> (u16, u16) {
        let rel = pos - rect.min;
        let r = (rel.y / cell.y).floor().clamp(0.0, f32::from(size.0 - 1)) as u16;
        let c = (rel.x / cell.x).floor().clamp(0.0, f32::from(size.1 - 1)) as u16;
        (r, c)
    };
    if response.drag_started() {
        tab.drag_anchor = response.interact_pointer_pos().map(to_cell);
        tab.selection = None;
    }
    if response.dragged()
        && let (Some(anchor), Some(pos)) = (tab.drag_anchor, response.interact_pointer_pos())
    {
        tab.selection = Some(Selection::new(anchor, to_cell(pos)));
    }
    if response.double_clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let (r, c) = to_cell(pos);
        tab.selection = session.with_screen(|s| word_at(s, r, c));
    } else if response.clicked() {
        tab.selection = None;
    }

    // Roda mouse: scrollback, atau panah di layar alternatif (less, vim).
    if response.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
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

    // Keyboard: event yang ditangani dibuang agar editor di bawah tidak menerimanya.
    if focused {
        let (app_cursor, bracketed) =
            session.with_screen(|s| (s.application_cursor(), s.bracketed_paste()));
        let mut out: Vec<u8> = Vec::new();
        let mut copy = false;
        ui.input_mut(|i| {
            // Text yang ikut Ctrl (atau Alt di Windows/Linux) dibuang karena Key
            // membawanya; AltGr (Ctrl+Alt) tetap lewat Text.
            let m = i.modifiers;
            let ctrl_held = !m.mac_cmd
                && ((m.ctrl && !m.alt) || (m.alt && !m.ctrl && !cfg!(target_os = "macos")));
            i.events.retain(|ev| {
                if ctrl_held && matches!(ev, egui::Event::Text(_)) {
                    return false;
                }
                match egui_to_term(ev, app_cursor) {
                    Some(TermInput::Bytes(b)) => {
                        out.extend(b);
                        false
                    }
                    Some(TermInput::Paste(text)) => {
                        out.extend(keys::encode_paste(&text, bracketed));
                        false
                    }
                    Some(TermInput::Copy) => {
                        copy = true;
                        false
                    }
                    None => true,
                }
            });
        });
        if copy {
            match &tab.selection {
                Some(sel) => {
                    let text = session.with_screen(|s| screen::selected_text(s, sel));
                    ui.ctx().copy_text(text);
                    copied = true;
                }
                // Tanpa pilihan, Ctrl+C di Windows/Linux = interupsi.
                None if !cfg!(target_os = "macos") => out.push(0x03),
                None => {}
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
        if row.runs.is_empty() {
            continue;
        }
        let mut job = egui::text::LayoutJob::default();
        for run in &row.runs {
            job.append(
                &run.text,
                0.0,
                egui::TextFormat {
                    font_id: font_id.clone(),
                    color: color(run.fg),
                    background: run.bg.map(color).unwrap_or(egui::Color32::TRANSPARENT),
                    italics: run.italic,
                    underline: if run.underline {
                        egui::Stroke::new(1.0, color(run.fg))
                    } else {
                        egui::Stroke::NONE
                    },
                    ..Default::default()
                },
            );
        }
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let pos = rect.min + egui::vec2(0.0, r as f32 * cell.y);
        painter.galley(pos, galley, color(palette.fg));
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
    session.take_dirty();

    response.context_menu(|ui| {
        if ui
            .add_enabled(tab.selection.is_some(), egui::Button::new("Copy"))
            .clicked()
        {
            if let Some(sel) = &tab.selection {
                let text = session.with_screen(|s| screen::selected_text(s, sel));
                ui.ctx().copy_text(text);
                copied = true;
            }
            ui.close();
        }
        if ui.button("Paste").clicked() {
            // Clipboard dibaca oleh egui-winit; hasilnya tiba sebagai
            // Event::Paste di frame berikutnya, saat terminal masih fokus.
            response.request_focus();
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
        if ui.button("Clear").clicked() {
            // Ctrl+L: shell menggambar ulang layar kosong.
            session.write(vec![0x0c]);
            ui.close();
        }
    });

    if let SessionStatus::Exited(code) = status {
        let msg = match code {
            Some(c) => format!("Process exited with code {c}"),
            None => "Process was stopped".to_string(),
        };
        exited_overlay(ui, rect, &msg, tab.id, actions);
    }
    (focused, copied, Some(size))
}

/// Pesan "Process exited" dengan tombol Restart di tengah area terminal.
fn exited_overlay(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    msg: &str,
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
    let box_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(320.0, 72.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(box_rect), |ui| {
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(msg)
                    .size(tokens::TEXT_BODY)
                    .color(style::tone_color(&ctx, Tone::Muted)),
            );
            ui.add_space(tokens::SPACE_SM);
            if ui.button("Restart").clicked() {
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
        toggle(&mut t);
        assert!(t.terminal.visible);
        assert_eq!(t.terminal.tabs.len(), 1);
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
