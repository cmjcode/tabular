# Wave 7I: SSH / SFTP Browser (outline)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: expanded 2026-12-19** (lane agent). Tasks below replace the outline; build and tests are deferred to the end of the roadmap (owner rule), so every task is committed without `cargo check`.

**Goal:** Browse, download, upload and open (File Viewer) files on the SSH host of a connection that already has SSH settings, and open an SSH shell in the embedded terminal, without entering the credentials again.

**Architecture:** Reuse the OpenSSH client the tunnel already uses (`src/ssh_tunnel.rs`: `build_ssh_args` :236 builds options for key/password auth, jump host `-J`, host-key policy; password auth runs through `sshpass -e` with `SSHPASS` in the child env, :331-367). Headless `src/sftp/`:
- `args.rs` derives `sftp`/`ssh` arguments from `ConnectionConfig` (`ssh_host`, `ssh_port`, `ssh_username`, `ssh_auth_method`, `ssh_private_key`, `ssh_jump_host`, `ssh_accept_unknown_host_keys`; `src/models/structs.rs:2283-2292`) by extracting the shared part of `build_ssh_args` into `ssh_tunnel::common_ssh_options(conn) -> Vec<String>` (no `-N`/`-L`);
- `batch.rs` runs `sftp -b -` with commands on stdin (`ls -la`, `get`, `put`, `rm`, `mkdir`, `rename`) and parses `ls -l` output.

UI `src/window_egui/sftp_ui.rs`: a tab "Files: <connection>" with a path bar and a list; "Open SSH Terminal" starts a Wave 7B session with program `ssh` and the same options.

**Tech Stack:** system `ssh`/`sftp` (and `sshpass` for password auth, as today). No Rust SSH crate (`russh`/`ssh2` rejected: a second SSH stack with different host-key and agent behaviour than the tunnel users already trust).

**Spec:** roadmap §4 row 10: "**Browser SSH/SFTP** memakai tunnel yang sudah ada | Infrastruktur SSH sudah tersedia | M".

## Decisions

- D1 Desktop only. Depends on Wave 7B for the shell part; the file browser stands alone.
- D2 Host-key policy is the connection's (`ssh_accept_unknown_host_keys`); no new "trust" switch.
- D3 Writes (upload, delete, rename) need confirmation (`confirm_dialog_with`, `Destructive` for delete/overwrite); connections tagged Production show a `Tone::Danger` banner.
- D4 Downloads go to a temp dir under `<data dir>/sftp_cache/<connection id>/` for "Open", or to a user-chosen path for "Download…"; "Save back" from the File Viewer uploads with a conflict check (remote mtime/size unchanged since download).

## Review Focus

1. Passwords and key passphrases never appear in process arguments (only `SSHPASS` env for the child, as the tunnel does) or logs.
2. File names with spaces, quotes, newlines or leading `-` are quoted correctly in sftp batch commands (sftp batch quoting rules, tested).
3. Jump hosts and non-22 ports work exactly like the tunnel for the same connection.
4. Large directories (10 000 entries) list in a background job and render virtualised.
5. "Save back" refuses to overwrite a remote file that changed since it was opened.

## Tasks (outline, kept for reference)

1. **Extract `common_ssh_options`** from `build_ssh_args` with the existing tunnel tests unchanged; new test `common_options_match_tunnel_options`.
2. **sftp batch runner + quoting** (`batch.rs`): `pub fn run_batch(conn, cmds: &[SftpCmd]) -> Result<String, SftpError>`; tests for quoting and `ls -l` parsing (GNU, BusyBox, macOS formats).
3. **Operations**: list/get/put/rm/mkdir/rename with timeouts and cancel; integration test behind `TABULAR_TEST_SSH_URL` (skipped when unset, like the live DB tests).
4. **Files tab UI** with path bar, breadcrumbs, list, context menu, drag-and-drop upload; opens files in the File Viewer.
5. **Save back with conflict check**.
6. **"Open SSH Terminal"** using `terminal::session::TerminalSession::spawn` with `ssh` + options (requires 7B).
7. **Menu (connection context menu "Browse Files over SSH", Tools menu), palette, docs.**

## Left for later

Remote tail in the Log Viewer (7F), port-forward manager UI, SCP fallback for hosts without the sftp subsystem.

## Expanded tasks

### Global constraints (this lane)

- Branch `roadmap/wave-7i-ssh-sftp-browser`, worktree `.worktrees/wave-7`. No `cargo check/build/test/clippy` (owner rule: build and tests run once at the end of the roadmap). Format only with `rustfmt --edition 2024 <file>` on changed files (never `lib.rs`/`mod.rs`, never `cargo fmt`).
- Headless code in `src/sftp/` never imports `egui`/`window_egui` and takes `&ConnectionConfig` (never serialized).
- Secrets: the SSH password reaches the child only as `SSHPASS` in its environment (`sshpass -e`), exactly like the tunnel. Never in argv, logs, files, AI or Engram. Key paths are passed with `-i`.
- UI: English strings, `egui_icons::icons::ICON_*`, `style::tokens`, `style::Tone`, `style::confirm_dialog_with`; no I/O on the render path (jobs via `Tabular::spawn_then_once` + `tokio::task::spawn_blocking`); no `block_on`.

### Rulings (lane agent)

- R1 **Window, not tab.** The Files browser is an `egui::Window` per connection (`Tabular::sftp`, like `api_docs`/`trail`), not a `QueryTab` kind. Reason: the special-tab checklist touches ~15 shared sites that lanes 7E–7H edit in parallel; a window needs three (`mod.rs`, `init.rs`, `app_impl.rs` render chain) and has nothing to restore (listings are transient).
- R2 **Port flag differs:** `ssh -p`, `sftp -P`. `common_ssh_options` therefore returns only `-o …`, `-J`, `-i`; the port flag and `user@host` are added by each caller (`build_ssh_args`, `sftp::args`).
- R3 **Option order:** our `-o BatchMode=no` (password auth) comes before `-b -`, because `sftp -b` appends `-oBatchMode=yes` and OpenSSH keeps the first value.
- R4 **Listing with `ls -lna`:** with `-n` sftp formats the entry itself (`ls_file`), so the format is the client's and not the server's (`GNU`/`BusyBox`/`macOS` longnames differ). The parser still accepts server longnames (with `@`/`+` after the mode and `-> target` for links) as a fallback. `LC_ALL=C` in the child env keeps month names English.
- R5 **Quoting:** every path argument is wrapped in double quotes with `\` and `"` escaped; sftp treats glob characters inside quotes literally. A path that starts with `-` is prefixed with `./`. Paths containing `\n` or `\r` are refused (`SftpError::InvalidName`): a batch line cannot carry them.
- R6 **Conflict check:** "Save back" re-lists the file and compares size and the listed modification time with the values seen at download (minute resolution of `ls -l`; documented). A changed file is refused with a message; the user can download again.
- R7 **Save back is explicit:** saving a downloaded copy in the File Viewer does not upload. It queues a confirmation "Upload changes to <host>?" (`ConfirmTone::Neutral`, Production connections show the danger banner in the dialog body).
- R8 **SSH terminal:** a new `terminal_ui::open_launch(t, spec)` starts a session from a ready `LaunchSpec` (program `ssh` or `sshpass`), and Restart reuses that spec. `LaunchSpec`'s `Debug` prints environment keys only, so `SSHPASS` never shows up in a log line.
- R9 Live test behind `TABULAR_TEST_SSH_URL` (`ssh://user@host:port/path`, key auth through the agent); skipped when unset, so CI and the default `cargo test` make no network call.

### Task 1: Extract `common_ssh_options`

**Files:** modify `src/ssh_tunnel.rs`.
- `pub fn common_ssh_options(conn: &ConnectionConfig) -> Vec<String>`: `ServerAliveInterval=30`, `ServerAliveCountMax=3`, `ConnectTimeout=15`, auth options (`BatchMode`, `PreferredAuthentications=password`, `PubkeyAuthentication=no`), host-key policy, `-J`, `-i` (key auth only).
- `pub fn ssh_port(conn) -> String` (`parse_ssh_port` on `conn.ssh_port`), `pub fn ssh_destination(conn) -> String` (`user@host`), `pub fn uses_password(conn) -> bool`.
- `build_ssh_args` = `-N -o ExitOnForwardFailure=yes` + common + `-L` + `-p` + destination. Existing tests unchanged; new test `common_options_match_tunnel_options` (every common option appears in the tunnel args, no `-N`/`-L`/`-p` in common).

### Task 2: sftp batch runner and quoting

**Files:** create `src/sftp/mod.rs`, `src/sftp/args.rs`, `src/sftp/batch.rs`; modify `src/lib.rs` (`pub mod sftp;`).
- `mod.rs`: `SftpError` (`thiserror`: `NotConfigured`, `MissingPassword`, `InvalidName`, `Spawn`, `Timeout`, `Cancelled`, `Failed`, `Io`), `RemoteEntry { name, kind: EntryKind, size, modified, mode, link_target }`, `EntryKind { File, Dir, Link, Other }`, `join_remote`, `parent_remote`, `breadcrumbs`.
- `args.rs`: `SshProgram { program, args, env }` with a custom `Debug` that hides `env` values; `sftp_program(conn)` (`sftp` + common + `-P port` + `-b -` + destination, wrapped in `sshpass -e` for password auth), `ssh_program(conn)` (`ssh -t` + common + `-p port` + destination). Validation: host, user, password for password auth.
- `batch.rs`: `SftpCmd { Pwd, List(path), Stat(path), Get{remote,local}, Put{local,remote}, Remove(path), RemoveDir(path), Mkdir(path), Rename{from,to} }`, `quote_arg`, `render(cmds) -> Result<String>`, `parse_ls(out) -> Vec<RemoteEntry>`, `parse_pwd`, `run_batch(conn, cmds, timeout, cancel) -> Result<String, SftpError>` (spawn, write stdin, read stdout/stderr on threads, poll `try_wait` every 50 ms, kill + reap on timeout/cancel).
- Tests: `quotes_spaces_quotes_and_leading_dash`, `refuses_newlines_in_names`, `parses_client_ls_format`, `parses_gnu_busybox_and_macos_longnames`, `skips_dot_entries_and_echo_lines`, `parses_pwd_output`, `password_never_in_sftp_args`, `batch_mode_override_precedes_dash_b`.

### Task 3: Operations

**Files:** create `src/sftp/ops.rs`.
- `home(conn, cancel)`, `list(conn, path, cancel)`, `stat(conn, path, cancel) -> Option<RemoteEntry>`, `download(conn, remote, local, cancel)`, `upload(conn, local, remote, cancel)`, `remove(conn, entry_path, is_dir, cancel)`, `mkdir`, `rename`. Timeouts: `META_TIMEOUT` 60 s, `TRANSFER_TIMEOUT` 30 min. `cache_path(data_dir, conn_id, remote)` under `<data dir>/sftp_cache/<id>/` (remote path sanitised; never escapes the cache dir).
- `upload_checked(conn, local, remote, expected: &RemoteEntry, cancel) -> Result<(), SftpError::Conflict>`: Review Focus 5.
- Tests: `cache_path_stays_inside_cache_dir`, `conflict_detects_size_or_time_change`, live `live_list_home` behind `TABULAR_TEST_SSH_URL`.

### Task 4: Files window

**Files:** create `src/window_egui/sftp_ui.rs`; modify `src/window_egui/mod.rs` (module + `Tabular::sftp: sftp_ui::SftpUi`), `src/window_egui/init.rs`, `src/window_egui/app_impl.rs` (render chain next to `api_docs_ui::render`).
- `SftpUi { windows: Vec<FilesWindow>, opened: Vec<OpenedRemote>, pending_save_back: Option<PathBuf>, next_id }`; `FilesWindow { id, conn_id, title, production, path, path_input, entries, loading, error, selected, confirm: Option<PendingWrite>, rename_to, new_folder }`.
- `open(t, conn_id)` (toast when the connection has no SSH settings), `render(t, ctx)`, job keys `sftp:<window id>:<op>`.
- Toolbar: Up, Home, Refresh, path bar (Enter navigates), New Folder…, Upload…, Open SSH Terminal; breadcrumbs; list with `ScrollArea::show_rows` (virtualised, 10 000 rows); double-click folder = enter, file = Open; context menu Open / Download… / Rename… / Delete…; dropped files while the window is hovered = upload (with confirmation).
- Confirmations (`confirm_dialog_with`): Upload (Neutral; Destructive when it overwrites a listed name), Delete (Destructive, irreversible), Rename (Neutral). Production: `Tone::Danger` callout at the top.

### Task 5: Save back with conflict check

**Files:** `src/window_egui/sftp_ui.rs`, `src/window_egui/file_viewer_ui.rs` (two call sites after a successful save).
- `OpenedRemote { local, conn_id, remote, seen: RemoteEntry }` recorded when Open finishes; `after_local_save(t, path)` queues the confirmation; confirming runs `ops::upload_checked`; success refreshes `seen` and the window listing; conflict → error toast "… changed on the server since you opened it".

### Task 6: Open SSH Terminal

**Files:** `src/terminal/mod.rs` (`Debug` for `LaunchSpec` hides env values), `src/window_egui/terminal_ui.rs` (`TermTab::launch: Option<LaunchSpec>`, `pub fn open_launch(t, spec)`; `restart` reuses `launch`), `src/window_egui/sftp_ui.rs` (button builds the spec from `sftp::args::ssh_program`).

### Task 7: Menu, palette, docs

**Files:** `src/window_egui/sidebar_tree.rs` (connection context menu "Browse Files over SSH" for SSH connections, deferred through egui temp data like the environment menu), `src/window_egui/app_menu.rs` (Tools menu `Browse Files over SSH…` → `"Tools: Browse Files over SSH"`, palette row, `run_extra_command` arm: active connection, else toast; NEW_COMMANDS entry), `docs/WHATS_NEW.md` (`### SSH file browser` under 1.18.0), `docs/USER_GUIDE.md` (`## SSH File Browser`), `AGENTS.md` (layout row), `docs/adr/0062-sftp-over-system-openssh.md`.

## Ledger
- Task 1: complete (commits 63f21948..63f21948; build and tests deferred)
- Task 2: complete (commits b601cf45..b601cf45; build and tests deferred)
- Task 3: complete (commits afd57242..afd57242; build and tests deferred)
- Task 6: complete (commits 085115bc..085115bc; build and tests deferred) — done before Tasks 4-5 so the Files window could call `terminal_ui::open_launch`
- Task 4: complete (commits 43cdff30..43cdff30; build and tests deferred)
- Task 5: complete (commits 43cdff30..43cdff30, same commit as Task 4 — save back lives in `sftp_ui.rs`; build and tests deferred)
- Task 7: complete (commits 57542e1c..57542e1c; build and tests deferred)
- End of sub-plan: rebased on main 071562f9 (conflicts in AGENTS.md rows and NEW_COMMANDS resolved by keeping both sides), rustfmt on changed .rs files except mod.rs/lib.rs (build and tests deferred)
