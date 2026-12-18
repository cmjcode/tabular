# Wave 7B: Embedded Terminal (bottom panel, per project, cwd = repository)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A real terminal in a bottom panel under the editor, like VS Code's: one or more shell sessions per project, started in the project's repository folder, with colours, cursor keys, resize, scrollback, selection, copy and paste. `tabular test`, migrations and scripts run without leaving the app.

**Architecture:** Two layers.
- Headless `src/terminal/` (desktop only): `session.rs` owns a PTY and the child shell (`portable-pty`) plus a reader thread that feeds bytes into a `vt100::Parser` behind `Arc<Mutex<_>>`; `keys.rs` maps key events to byte sequences; `screen.rs` turns the `vt100` screen into styled rows; `launch.rs` decides shell, cwd and environment. None of it imports `egui`; `keys.rs` takes its own small key enum so it stays testable.
- UI `src/window_egui/terminal_ui.rs`: `egui::Panel::bottom("terminal_panel")` rendered between the AI right panel and the central panel, so it sits under the editor and not under the sidebar. It paints the grid with the painter (one `LayoutJob` per row), forwards input while focused, and requests a repaint when the reader thread gets output.

**Tech Stack:** Rust 2024, egui 0.36. New dependencies (desktop targets only, `[target.'cfg(not(any(target_os = "ios", target_os = "android")))'.dependencies]` block at `Cargo.toml:~219`):
- `portable-pty = "0.9"`: MIT, from the WezTerm project. Unix PTY via `openpty` and Windows ConPTY behind one API; spawns the child with the slave as its controlling terminal; `MasterPty::resize`. Brings `filedescriptor`, `nix`, `shell-words`, `serial2` and on Windows `winapi`/`winreg`.
- `vt100 = "0.16"`: MIT. VT100/xterm parser with a cell grid (`Screen::cell`, colours `Default|Idx|Rgb`, bold/italic/underline/inverse), scrollback, alternate screen, `application_cursor()` and `bracketed_paste()` mode flags, window title.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §4 row 1: "**Terminal tersemat** (panel bawah, per project, cwd = repo) | Alasan terbesar orang tetap pindah aplikasi; juga tempat menjalankan `tabular test`, migrasi, skrip | L".

## Decisions

- **D1 PTY + parser: `portable-pty` + `vt100`.** Considered `alacritty_terminal` (Apache-2.0): better VT fidelity, but it brings its own event loop, its own PTY layer and a larger API surface we would have to adapt to egui. `portable-pty` + `vt100` are two small MIT crates with a narrow API that fits the "reader thread → shared parser → painter" model. Revisit only if users report full-screen apps (`htop`, `vim`) rendering wrongly. Open decision for the owner.
- **D2 Licence and advisories gate:** CI runs `cargo deny check advisories bans sources` (`.github/workflows/rust.yml:131-139`); `deny.toml` has no `[licenses]` section. Task 1 runs `cargo deny check advisories bans sources` locally and `cargo audit`; any new advisory blocks the task (no new `ignore` entry without the owner).
- **D3 Platform:** desktop only. iOS builds the crate as a `staticlib` and cannot spawn processes; Android has no shell for users. `src/terminal/` and `terminal_ui.rs` are `#[cfg(not(any(target_os = "ios", target_os = "android")))]`; the menu entry exists everywhere (menus are `const`) and on mobile its handler shows the toast "The terminal is available in the desktop app".
- **D4 Shortcuts while focused:** when a terminal has keyboard focus, the global keymap is not consumed for `Ctrl+<letter>` (Windows/Linux `Cmd` maps to `Ctrl`, and the shell needs `Ctrl+C`, `Ctrl+W`, `Ctrl+R`...). Only `ToggleTerminal` and `QuickOpen` still work. On macOS, `Cmd+…` shortcuts keep working because the shell never sees `Cmd`.
- **D5 Environment for the child:** inherit the app's environment, then set `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=Tabular`, `TABULAR_DATA_DIR=<crate::config::get_data_dir()>` (so `tabular test` in the terminal sees the same data as the GUI), and prepend the directory of `std::env::current_exe()` to `PATH` so the `tabular` CLI resolves to this build.

## Global Constraints

- Branch `roadmap/wave-7b-terminal` from `main`, worktree `.worktrees/wave-0`. Never `git stash`. Keep edits local; `app_impl.rs` is edited by other waves.
- Comments in Bahasa Indonesia; UI strings in English. Icons from `egui_icons::icons::ICON_*` (`ICON_TERMINAL`, `ICON_ADD`, `ICON_CLOSE`, `ICON_DELETE`, `ICON_CONTENT_COPY` exist). Use `style::tokens` and `style::Tone`.
- No blocking call on the UI thread: reads happen on the per-session reader thread; writes to the PTY are small and go through a non-blocking `std::sync::mpsc` channel drained by a writer thread. `tests/no_block_on_in_ui.rs` must not grow.
- Processes started by the app are owned by it: closing a session kills its child; quitting Tabular kills all children (`Drop` + explicit `shutdown_all()` from the quit path next to `ssh_tunnel::shutdown_all()`).
- Use `.family(egui::FontFamily::Monospace)` for terminal text, never `.monospace()` under `override_font_id` (memory note `egui-override-font-id`). Cell width from `ctx.fonts(|f| f.glyph_width(&font_id, 'M'))`, row height from `f.row_height(&font_id)`.
- Gates per task: `cargo clippy --all-targets -- -D warnings`; `rustfmt --edition 2024 <files>`; `cargo test --lib terminal::` + task tests; UI tasks also `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system --test no_block_on_in_ui`. Windows CI failures do not block yet, but `cargo check --target x86_64-pc-windows-msvc` must compile if the toolchain is installed.
- Disk is nearly full: clean `target/debug/incremental` if over ~10 GB and no cargo runs.

## Review Focus

1. **`Ctrl+C` in a focused terminal interrupts the shell process and never copies or closes a tab** on Windows/Linux; `Ctrl+W` deletes a word instead of closing the tab. Test `focused_terminal_keeps_ctrl_letters` (Task 6).
2. **A session whose shell exits** (`exit`, crash, missing shell binary) shows "Process exited with code N" in the panel and a Restart button, and never leaves a zombie or a dead reader thread spinning. Test `exit_status_is_reported` (Task 1).
3. **Huge output** (`yes | head -n 200000`, `cat` of a 50 MB log) keeps the UI responsive: the reader coalesces bytes, the parser keeps at most `SCROLLBACK_LINES = 5000` lines, and repaint requests are throttled to one per frame. Test `scrollback_is_bounded` (Task 3).
4. **Pasting multi-line text** into a shell with bracketed paste on wraps it in `ESC[200~ … ESC[201~` so it is not executed line by line; with bracketed paste off, `\n` becomes `\r`. Test `paste_respects_bracketed_mode` (Task 2).
5. **Project without a cloned repository** opens the terminal in the user's home directory and says so in the session title ("~"), never in the app's working directory or a non-existent path. Test `cwd_falls_back_to_home` (Task 4).

---

### Task 1: Dependencies and the PTY session

**Files:**
- Modify: `Cargo.toml` (desktop target block, after `rmcp`: `portable-pty = "0.9"` and `vt100 = "0.16"`, comment `# Terminal tersemat (Wave 7B): PTY lintas OS + parser VT; keduanya MIT.`)
- Create: `src/terminal/mod.rs`, `src/terminal/session.rs`
- Modify: `src/lib.rs` (`#[cfg(not(any(target_os = "ios", target_os = "android")))] pub mod terminal;` near `pub mod table_group;`)

**Interfaces:**
```rust
pub const SCROLLBACK_LINES: usize = 5000;
#[derive(Debug, thiserror::Error)]
pub enum TerminalError { #[error("Could not open a terminal: {0}")] Pty(String), #[error("Could not start {shell}: {reason}")] Spawn { shell: String, reason: String } }
pub struct LaunchSpec { pub program: String, pub args: Vec<String>, pub cwd: std::path::PathBuf, pub env: Vec<(String, String)>, pub title: String }
pub enum SessionStatus { Running, Exited(Option<i32>) }
pub struct TerminalSession { /* master, writer tx, child, parser: Arc<Mutex<vt100::Parser>>, dirty: Arc<AtomicBool>, status */ }
impl TerminalSession {
    pub fn spawn(spec: &LaunchSpec, rows: u16, cols: u16, on_output: Box<dyn Fn() + Send>) -> Result<Self, TerminalError>;
    pub fn write(&self, bytes: Vec<u8>);                  // non-blocking: kirim ke thread penulis
    pub fn resize(&self, rows: u16, cols: u16);           // PTY + parser; abaikan bila sama
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R;
    pub fn set_scrollback(&self, offset: usize);
    pub fn take_dirty(&self) -> bool;
    pub fn poll_status(&mut self) -> &SessionStatus;     // try_wait, tidak memblok
    pub fn kill(&mut self);
}
impl Drop for TerminalSession { /* kill + join thread pembaca dengan batas waktu */ }
pub fn shutdown_all();                                   // dipanggil saat quit; registry global Weak
```
- `on_output` is called by the reader thread after each read (the UI passes a closure calling `ctx.request_repaint()`); it is cheap and may be called often, egui coalesces repaints.
- The reader thread exits on EOF or error; `poll_status` then reports `Exited(code)`.

- [ ] **Step 1: Write failing tests** (`#[cfg(all(test, unix))]` in `session.rs`):
  - `spawns_and_reads_output`: spec `program: "/bin/sh"`, `args: ["-c", "printf 'hello\\033[1mbold'"]`; poll up to 5 s until `with_screen(|s| s.contents())` contains `"hellobold"` and the cell at `(0, 5)` is bold.
  - `exit_status_is_reported`: `sh -c "exit 3"` → within 5 s `poll_status()` is `Exited(Some(3))`; a missing program `"/nonexistent/shell"` → `Err(TerminalError::Spawn { .. })`.
  - `resize_changes_screen_size`: after `resize(10, 40)`, `with_screen(|s| s.size()) == (10, 40)` and `sh -c 'stty size'` printed by a new session started at 10×40 shows `"10 40"`.
- [ ] **Step 2:** `cargo test --lib terminal::session` → FAIL.
- [ ] **Step 3:** Implement with `portable_pty::{native_pty_system, CommandBuilder, PtySize}`; drop the slave after `spawn_command`; reader via `master.try_clone_reader()` with a 64 KB buffer; writer via `master.take_writer()` on its own thread. Check the exact `vt100` 0.16 API with `cargo doc -p vt100 --no-deps` (in 0.16 `set_size`/`set_scrollback` live on `parser.screen_mut()`).
- [ ] **Step 4:** → PASS. Run `cargo deny check advisories bans sources` and `cargo audit`: no new failures. Record new crates with `cargo tree -e normal -i portable-pty`.
- [ ] **Step 5:** Commit `feat(terminal): PTY session with vt100 screen (portable-pty, vt100: MIT)`.

### Task 2: Key and paste encoding

**Files:**
- Create: `src/terminal/keys.rs`

**Interfaces:**
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermKey { Enter, Backspace, Tab, Escape, Up, Down, Left, Right, Home, End, PageUp, PageDown, Insert, Delete, F(u8), Char(char) }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods { pub ctrl: bool, pub alt: bool, pub shift: bool }
pub fn encode_key(key: TermKey, mods: Mods, app_cursor: bool) -> Option<Vec<u8>>;
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8>;
```
- Exact sequences: Enter `\r`; Backspace `0x7f`; Tab `\t`, Shift+Tab `ESC[Z`; arrows `ESC[A..D`, with `app_cursor` `ESCOA..D`; with modifiers `ESC[1;<m>A` where `m = 1 + shift + 2*alt + 4*ctrl`; Home/End `ESC[H`/`ESC[F`; PageUp/Down `ESC[5~`/`ESC[6~`; Insert `ESC[2~`; Delete `ESC[3~`; F1-F4 `ESCOP..S`, F5 `ESC[15~`, F6-F8 `ESC[17~..19~`, F9-F10 `ESC[20~`/`ESC[21~`, F11-F12 `ESC[23~`/`ESC[24~`. `Ctrl+<letter>` → `letter & 0x1f`; `Ctrl+Space` → `0x00`; `Ctrl+[` → ESC; Alt+char → ESC prefix.
- Paste: strip `ESC[201~` from the text (prevents escaping bracketed mode), then bracketed → `ESC[200~ text ESC[201~`; not bracketed → `\r\n` and `\n` → `\r`.

- [ ] **Step 1: Write failing tests:** `arrows_follow_cursor_mode`, `ctrl_letters_become_control_bytes` (`Ctrl+C` → `[0x03]`, `Ctrl+W` → `[0x17]`), `modified_arrows` (`Ctrl+Left` → `ESC[1;5D`), `function_keys`, `paste_respects_bracketed_mode` (including the `ESC[201~` injection case).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(terminal): xterm key and paste encoding`.

### Task 3: Screen to styled rows

**Files:**
- Create: `src/terminal/screen.rs`

**Interfaces:**
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);
pub struct Palette { pub fg: Rgb, pub bg: Rgb, pub ansi: [Rgb; 16] }
impl Palette { pub fn dark() -> Self; pub fn light() -> Self; }   // dipilih dari ctx.style().visuals.dark_mode di UI
pub struct Run { pub text: String, pub fg: Rgb, pub bg: Option<Rgb>, pub bold: bool, pub italic: bool, pub underline: bool }
pub struct RowView { pub runs: Vec<Run> }
pub struct ScreenView { pub rows: Vec<RowView>, pub cursor: Option<(u16, u16)>, pub title: String }
pub fn color_of(c: vt100::Color, palette: &Palette, is_fg: bool) -> Rgb; // Idx 0-15 palet, 16-231 kubus 6x6x6, 232-255 abu-abu
pub fn view(screen: &vt100::Screen, palette: &Palette) -> ScreenView; // gabung sel bergaya sama menjadi satu Run; inverse menukar fg/bg; bold + idx 0-7 → warna terang 8-15
```

- [ ] **Step 1: Write failing tests** (feed bytes into `vt100::Parser::new(5, 20, SCROLLBACK_LINES)`):
  - `merges_runs_and_colours`: `"ab\x1b[31mcd\x1b[0m"` → row 0 has runs `"ab"` (default fg) and `"cd"` (ansi[1]).
  - `xterm_256_and_truecolor`: `color_of(Idx(196), ..) == Rgb(255, 0, 0)`, `Idx(232) == Rgb(8, 8, 8)`, `Rgb(1,2,3)` passes through.
  - `inverse_swaps`: `"\x1b[7mx"` → run fg = palette.bg, bg = Some(palette.fg).
  - `scrollback_is_bounded`: feed 20 000 lines into a parser with `SCROLLBACK_LINES`; `screen_mut().set_scrollback(usize::MAX)` then `screen().scrollback()` ≤ 5000.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(terminal): styled row view of the vt100 screen`.

### Task 4: Shell, cwd and environment per project

**Files:**
- Create: `src/terminal/launch.rs`

**Interfaces:**
```rust
pub struct LaunchInputs<'a> {
    pub project_name: Option<&'a str>,
    pub repo_paths: &'a [std::path::PathBuf], // repo project yang sudah di-clone, urutan GitRepo
    pub home: Option<std::path::PathBuf>,
    pub shell_env: Option<String>,             // $SHELL / %COMSPEC%
    pub exe_dir: Option<std::path::PathBuf>,
    pub data_dir: std::path::PathBuf,
    pub path_env: Option<String>,
}
pub fn launch_spec(inp: &LaunchInputs) -> LaunchSpec;
pub fn default_shell(shell_env: Option<&str>) -> (String, Vec<String>); // unix: $SHELL atau /bin/zsh (macOS) / /bin/bash, argumen ["-l"]; windows: pwsh.exe bila ada di PATH, else powershell.exe, else %COMSPEC%
```
- cwd: first entry of `repo_paths` that `is_dir()`, else `home`, else `/` (Windows `C:\`). Title: `"<project> · <folder name>"`, or `"~"` for home.
- Env per D5. The PATH separator is `:` on unix, `;` on Windows (`std::env::join_paths`).

- [ ] **Step 1: Write failing tests:** `cwd_prefers_existing_repo` (temp dir exists → used; a missing path first in the list is skipped), `cwd_falls_back_to_home` (no repos → home, title `"~"`), `env_sets_term_and_data_dir` (`TERM=xterm-256color`, `TABULAR_DATA_DIR` equals input, `PATH` starts with `exe_dir`), `shell_from_env_or_default`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(terminal): launch spec from project repository`.

### Task 5: Terminal panel (render, focus, resize)

**Files:**
- Create: `src/window_egui/terminal_ui.rs` (desktop cfg)
- Modify: `src/window_egui/mod.rs` (`#[cfg(not(any(target_os = "ios", target_os = "android")))] pub mod terminal_ui;`)
- Modify: `src/window_egui/app_impl.rs` (`Tabular` gets `pub terminal: terminal_ui::TerminalUi` (desktop cfg; field default in `Tabular::new`); in `update`, call `terminal_ui::render_panel(self, root_ui)` between `self.render_ai_right_panel(root_ui);` and `self.render_central_panel(root_ui);` at `app_impl.rs:~5475`)

**Interfaces:**
```rust
pub struct TermTab { pub id: u64, pub project_id: Option<String>, pub session: Option<crate::terminal::session::TerminalSession>, pub title: String, pub scroll: usize, pub selection: Option<Selection> }
#[derive(Default)] pub struct TerminalUi { pub visible: bool, pub height: f32, pub tabs: Vec<TermTab>, pub active: Option<u64>, pub has_focus: bool, pub(crate) last_size: (u16, u16) }
pub fn toggle(t: &mut Tabular);                 // buka panel; bila belum ada sesi untuk project aktif, buat satu
pub fn new_session(t: &mut Tabular);            // LaunchInputs dari project aktif: repo = t.git.repos yang r.path.is_some() && r.in_project(&id)
pub fn render_panel(t: &mut Tabular, root_ui: &mut egui::Ui);
pub(crate) fn grid_size(avail: egui::Vec2, cell: egui::Vec2) -> (u16, u16); // min 2 baris, 10 kolom
```
- Panel: `egui::Panel::bottom("terminal_panel").resizable(true).default_size(260.0)`; header row: session tabs (`selectable_label` with `ICON_TERMINAL` + title), `ICON_ADD` "New terminal", `ICON_DELETE` "Kill terminal", `ICON_CLOSE` "Hide panel". Body: allocate the rect with `Sense::click_and_drag()`, request focus on click, paint background rect then one `LayoutJob` per row (`FontFamily::Monospace`, `tokens::TEXT_BODY`), cursor as a filled rect (or outline when unfocused). On size change, `session.resize(rows, cols)`.
- Only the active project's sessions are listed (`project_id == active`); sessions of other projects keep running and reappear when the user switches back.
- Exited session: grey overlay text "Process exited with code N" + button "Restart".

- [ ] **Step 1: Write failing tests** (in `terminal_ui.rs`, `#[cfg(all(test, unix))]` where a shell is needed):
  - `grid_size_rounds_down_with_minimum`: `grid_size(vec2(81.0, 33.0), vec2(8.0, 16.0)) == (2, 10)`; `grid_size(vec2(800.0, 320.0), vec2(8.0, 16.0)) == (20, 100)`.
  - `toggle_opens_one_session_for_the_active_project`: isolated `Tabular::new()` with a temp project; `toggle` twice → `visible` false again, still one tab, `project_id` = active id.
  - `sessions_are_scoped_to_the_project`: two projects, one session each; switching the active project changes the listed tabs; both sessions still `Running`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS; visual check (memory `egui-visual-check-screenshot`): `ls --color`, `git log --oneline --graph`, a 256-colour test line; no box glyphs, cursor visible.
- [ ] **Step 5:** Commit `feat(ui): bottom terminal panel per project`.

### Task 6: Keyboard input, paste and shortcut precedence

**Files:**
- Modify: `src/window_egui/terminal_ui.rs` (input mapping from `egui::Event`)
- Modify: `src/window_egui/app_impl.rs:4665-4760` (global keymap block: when `self.terminal.has_focus`, skip every `consume(...)` in this block except `Action::QuickOpen` and the new `Action::ToggleTerminal`, per D4)
- Modify: `src/keymap.rs` (new `Action::ToggleTerminal`, `ActionSpec { action: Action::ToggleTerminal, id: "toggle_terminal", label: "Toggle terminal", category: "Application", defaults: &["Ctrl+Backtick"] }`)

**Interfaces:**
- `pub(crate) fn egui_to_term(ev: &egui::Event) -> Option<TermInput>` where `enum TermInput { Bytes(Vec<u8>), Paste(String), Copy }`, using `keys::encode_key` / `encode_paste`. `Event::Text` → UTF-8 bytes (skip when Ctrl is held, the `Key` event carries it). `Event::Paste` → `Paste`. `Event::Copy` (Cmd+C on macOS, Ctrl+Shift+C elsewhere when a selection exists) → `Copy`.
- While focused, the panel calls `ui.input_mut(|i| i.events.retain(...))` to remove the events it handled, so the editor underneath never sees them, and sets `egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }` via `memory.set_focus_lock_filter`.

- [ ] **Step 1: Write failing tests:**
  - `focused_terminal_keeps_ctrl_letters`: a pure helper `pub(crate) fn keymap_allowed_while_terminal_focused(a: Action) -> bool` returns true only for `QuickOpen` and `ToggleTerminal`; and `egui_to_term(Key{C, ctrl})` → `Bytes([0x03])`, `Key{W, ctrl}` → `Bytes([0x17])`.
  - `toggle_terminal_shortcut_parses`: `Shortcut::parse("Ctrl+Backtick")` is `Some` and its display is non-empty (`keymap.rs:147` uses `egui::Key::from_name`, which knows `"Backtick"`).
  - `text_event_is_utf8`: `Event::Text("é")` → `Bytes([0xc3, 0xa9])`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS; manual check on macOS: `Ctrl+C` stops `sleep 100`, `Cmd+W` still closes the editor tab, arrow keys browse shell history, `vim` opens and quits.
- [ ] **Step 5:** Commit `feat(terminal): keyboard, paste and shortcut precedence while focused`.

### Task 7: Selection, copy and scrollback

**Files:**
- Modify: `src/window_egui/terminal_ui.rs`, `src/terminal/screen.rs` (`pub fn selected_text(screen: &vt100::Screen, sel: &Selection) -> String`)

**Interfaces:**
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection { pub start: (u16, u16), pub end: (u16, u16) } // (row, col) layar, inklusif, dinormalisasi
pub fn selected_text(screen: &vt100::Screen, sel: &Selection) -> String; // baris dipangkas spasi kanan, digabung '\n'; baris yang wrap tidak diberi '\n' (Screen::row_wrapped)
```
- Mouse drag selects (highlight with `Tone::Info` alpha 60); double-click selects a word (`[A-Za-z0-9_./-]+`); copy via `Event::Copy` or right-click menu "Copy" / "Paste" / "Clear". Mouse wheel changes `scroll` (lines) through `set_scrollback`; any key input resets `scroll` to 0. When the app inside enables mouse reporting (`screen.mouse_protocol_mode() != None`), wheel events are sent as arrow keys only in the alternate screen (simple rule; full mouse reporting is out of scope).

- [ ] **Step 1: Write failing tests:** `selected_text_trims_and_joins_wrapped_rows` (a 10-column parser fed `"0123456789abc\r\nxy"`: selecting rows 0-2 gives `"0123456789abc\nxy"`), `selection_normalizes_reverse_drag`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS; manual: select across lines, copy, paste into the editor.
- [ ] **Step 5:** Commit `feat(terminal): selection, copy and scrollback`.

### Task 8: Menu, palette, lifecycle and docs

**Files:**
- Modify: `src/window_egui/app_menu.rs` (View menu: `Item("Toggle Terminal", "View: Toggle Terminal", Some(Action::ToggleTerminal))` after `"Toggle Query History"`; Tools menu: `Item("New Terminal", "Tools: New Terminal", None)`; `PALETTE_COMMANDS` entries `("View: Toggle Terminal", "Show or hide the terminal panel")`, `("Tools: New Terminal", "Open a new terminal in the project's repository folder")`; handlers in `run_extra_command`, mobile cfg → toast per D3)
- Modify: `src/window_egui/app_impl.rs:5768` (the exit hook that already calls `crate::ssh_tunnel::shutdown_all()`): also call `crate::terminal::session::shutdown_all()` (desktop cfg)
- Modify: `src/window_egui/status_bar.rs` (a small `ICON_TERMINAL` button "Toggle terminal" next to the background-tasks counter)
- Modify: `docs/USER_GUIDE.md` (section "Terminal"), `docs/WHATS_NEW.md`, `AGENTS.md` Layout row ("Terminal | `src/terminal/` (headless PTY, keys, screen, launch), `src/window_egui/terminal_ui.rs` | Desktop only; portable-pty + vt100; cwd = first cloned repo of the active project; `TABULAR_DATA_DIR` and the app's bin dir are passed to the shell; children are killed on quit")

**Interfaces:**
- Consumes: `terminal_ui::{toggle, new_session}`, `terminal::session::shutdown_all`, `Action::ToggleTerminal`.
- The terminal panel's visibility and height are saved in preferences (same mechanism as `show_ai_panel`); sessions are **not** restored at startup (a restarted shell would not have the old state; we never auto-run anything).

- [ ] **Step 1: Write failing tests:** `terminal_commands_are_handled` in `app_menu.rs` tests (both keys handled and listed); `shutdown_all_kills_children` in `session.rs` (`sh -c 'sleep 30'`, `shutdown_all()`, status becomes `Exited(_)` within 2 s).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement and write the docs. **Step 4:** → PASS; full gates (`clippy` both feature sets, `cargo fmt --all --check`, `cargo test`).
- [ ] **Step 5:** Commit `feat(terminal): menu, palette, status bar toggle, kill children on quit`. Mark roadmap §4 row 1 `*Selesai (Wave 7B).*`.

## Left for later

- Shell integration (OSC 7 cwd tracking, OSC 133 command marks), clickable `file:line` links that open the File Viewer (shared with the log viewer, Wave 7F).
- "Run in terminal" actions from other tools (`tabular test run <suite>` from the test tab, a migration from the SQL tab).
- Full mouse reporting for TUI apps; ligatures; GPU text atlas for very large panels.
- Split terminals side by side.
