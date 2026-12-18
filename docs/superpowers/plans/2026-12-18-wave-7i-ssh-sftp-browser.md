# Wave 7I: SSH / SFTP Browser (outline)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: outline.** Expand each task with `superpowers:writing-plans` before execution.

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

## Tasks (outline)

1. **Extract `common_ssh_options`** from `build_ssh_args` with the existing tunnel tests unchanged; new test `common_options_match_tunnel_options`.
2. **sftp batch runner + quoting** (`batch.rs`): `pub fn run_batch(conn, cmds: &[SftpCmd]) -> Result<String, SftpError>`; tests for quoting and `ls -l` parsing (GNU, BusyBox, macOS formats).
3. **Operations**: list/get/put/rm/mkdir/rename with timeouts and cancel; integration test behind `TABULAR_TEST_SSH_URL` (skipped when unset, like the live DB tests).
4. **Files tab UI** with path bar, breadcrumbs, list, context menu, drag-and-drop upload; opens files in the File Viewer.
5. **Save back with conflict check**.
6. **"Open SSH Terminal"** using `terminal::session::TerminalSession::spawn` with `ssh` + options (requires 7B).
7. **Menu (connection context menu "Browse Files over SSH", Tools menu), palette, docs.**

## Left for later

Remote tail in the Log Viewer (7F), port-forward manager UI, SCP fallback for hosts without the sftp subsystem.
