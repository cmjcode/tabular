# Wave 4c: In-App Credential Prompts and Network Progress

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fetch, pull, push and clone that need a username, password, SSH key passphrase or host-key confirmation ask the user in a Tabular dialog instead of failing. While they run, the repository header shows the phase and percentage, with Cancel.

**Architecture:**
- Tabular is its own askpass helper. For an operation the user started, git runs with:
  - `GIT_ASKPASS` and `SSH_ASKPASS` pointing at the Tabular executable,
  - `SSH_ASKPASS_REQUIRE=force`,
  - `TABULAR_ASKPASS_DIR` pointing at a private per-operation folder (0700).
- When git runs `tabular "<prompt>"`, `agent::cli::try_run_from_args` sees `TABULAR_ASKPASS_DIR` before it looks at the arguments. It writes a request file, waits for an answer file, prints the answer and exits.
- The git job thread watches that folder through a tick hook in `cli::run_opts` and forwards the prompt to the UI over the existing `GitUiState` channel. The dialog's answer goes back over a per-operation `mpsc` channel. Answers are never logged or stored by Tabular.
- Progress comes from `--progress` stderr, which a reader thread streams line by line (split on `\r` and `\n`) into a pure parser.

**Tech Stack:** Rust 2024, std `mpsc`, eframe/egui 0.36, `git` CLI, OpenSSH ≥ 8.4 for `SSH_ASKPASS_REQUIRE`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 8 ("Prompt kredensial dalam aplikasi (askpass) dan progres operasi jaringan"). Gap: §2.3 last row (`src/git/cli.rs:56`: `GIT_TERMINAL_PROMPT=0`, no prompt).

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English. Icons: `egui_icons::icons::ICON_*` only.
- `src/git/` stays headless. No process, file or network work in render paths. The dialog only reads state and sends on a channel.
- **Secrets:** the typed password/passphrase is never logged (no `log::*!` with it, no `Debug` derive that prints it), never written to `git_repos.json`, prefs or the outbox, and the `String` is overwritten after sending. Answer files are created 0600 and deleted right after reading. The askpass folder is 0700 and removed when the operation ends (`Drop`).
- The askpass client mode only runs when `TABULAR_ASKPASS_DIR` is set and points at a folder owned by the current user with mode 0700 (unix). Otherwise it exits 1 without printing.
- Background git calls that the user did not start (status, log, Merge Review insights fetch in `git/review/local.rs`, repo_setup scans) keep the current "never prompt" behaviour.
- `agent::cli::try_run_from_args` is already gated `#[cfg(not(any(target_os = "ios", target_os = "android")))]` (`src/lib.rs:289`). Keep askpass inside that gate.
- New commands/prefs: Preferences > Git (`src/window_egui/git_prefs.rs`). Settings go in `GitSettings` (`src/git/repos.rs:102`) with `#[serde(default)]`.
- Depends on Wave 4a Task 1 (`cli::run_opts`, `RunOpts`, `test_support`).
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` stay green. `tests/no_block_on_in_ui.rs` stays green.

## Review Focus

1. **The user cancels the dialog, or never answers.** Git must not hang forever. Cancel writes a cancel answer, so askpass exits 1 and git fails with the existing `GitError::Auth`. With no answer after 120 s, askpass times out the same way, and the toast says "Sign-in was cancelled". Test: `client_times_out_and_cancel_exits_nonzero` (Task 2).
2. **Two repositories prompt at once.** Each operation has its own folder and channel, so an answer never reaches the wrong git process. Test: `two_sessions_do_not_cross` (Task 2).
3. **The password never reaches logs.** `cli::run_opts` logs nothing of the env, and `describe()` (`git_jobs.rs:2151`) shows only the redacted stderr. Test: `askpass_env_debug_has_no_answer` (Task 4) and a grep check in Task 6.
4. **The SSH host-key question** ("Are you sure you want to continue connecting (yes/no/[fingerprint])?") is shown as a yes/no with the fingerprint, not as a password field. Test: `prompt_kind_classification` (Task 2).
5. **Progress lines with `\r` and no `\n`** (git rewrites one line in place) still update the bar. Test: `stream_splits_on_carriage_return` (Task 1).

---

### Task 1: Streaming stderr, tick hook, progress parser

**Files:**
- Create: `src/git/progress.rs` (`pub mod progress;` in `src/git/mod.rs`)
- Modify: `src/git/cli.rs` (`RunOpts` from Wave 4a; stderr reader :92-99; wait loop :106-136)
- Test: `src/git/progress.rs`, `src/git/cli.rs`

**Interfaces:**
- Produces:
  ```rust
  // progress.rs
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct Progress { pub phase: String, pub percent: Option<u8>, pub done: Option<u64>, pub total: Option<u64> }
  pub fn parse_line(line: &str) -> Option<Progress>; // strips "remote: ", reads "Phase:  45% (450/1000)…"
  // cli.rs: RunOpts gains
  pub stderr_lines: Option<&'a std::sync::mpsc::Sender<String>>, // each \r- or \n-terminated chunk, trimmed, non-empty
  pub on_tick: Option<&'a mut dyn FnMut()>,                      // called every loop pass (~20 ms) in the calling thread
  ```
  `RunOpts` stops being `Copy`/`Clone` once it has `&mut`; pass it as `&mut RunOpts` (adjust `run_opts` to `opts: &mut RunOpts`). The full stderr is still collected for `clean_stderr` and errors.
- [ ] **Step 1: Write failing tests:**
  - `parse_receiving`: `"Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s"` → phase `"Receiving objects"`, 45, 450, 1000.
  - `parse_remote_prefix`: `"remote: Counting objects: 100% (5/5), done."` → phase `"Counting objects"`, 100.
  - `parse_plain_line_is_none`: `"From github.com:org/app"` → `None`.
  - `stream_splits_on_carriage_return` in `cli.rs`: a pure helper `fn split_chunks(buf: &mut String, incoming: &str) -> Vec<String>` gives `"A: 1%\rA: 2%\r"` → `["A: 1%", "A: 2%"]`, with a partial tail kept in `buf`.
  - `on_tick_is_called`: `run_opts(.., ["--version"], .. on_tick counts)` → count ≥ 1.
- [ ] **Step 2:** `cargo test --lib git::progress git::cli` → FAIL.
- [ ] **Step 3:** Implement. The stderr reader thread reads 4 KiB chunks, keeps the full text and, when `stderr_lines` is set, sends each chunk from `split_chunks`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): stream git progress and call a tick hook while waiting`.

### Task 2: Askpass protocol (headless)

**Files:**
- Create: `src/git/askpass.rs` (`pub mod askpass;`)
- Test: `src/git/askpass.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum PromptKind { Username, Password, Passphrase, HostKey, Other }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct AskRequest { pub id: String, pub prompt: String, pub kind: PromptKind }
  pub fn classify(prompt: &str) -> PromptKind; // "Username for" → Username; "Password for" → Password; "Enter passphrase" → Passphrase; "continue connecting" → HostKey; else Other
  pub struct AskpassSession { dir: PathBuf }  // Drop removes dir
  impl AskpassSession {
      pub fn new() -> std::io::Result<Self>;    // <temp>/tabular-askpass-<pid>-<nanos>, 0700 on unix
      pub fn dir(&self) -> &Path;
      pub fn env(&self, exe: &Path) -> Vec<(String, String)>; // GIT_ASKPASS, SSH_ASKPASS=exe; SSH_ASKPASS_REQUIRE=force; TABULAR_ASKPASS_DIR=dir; DISPLAY=":0" only when unset on unix (older ssh needs it)
      pub fn poll(&self) -> Option<AskRequest>; // reads one new req-<id>.txt; skips ids already returned
      pub fn answer(&self, id: &str, value: Option<&str>) -> std::io::Result<()>; // writes resp-<id>.tmp then renames to resp-<id>; None = cancel marker "\u{18}"
  }
  #[derive(Debug, thiserror::Error, PartialEq, Eq)]
  pub enum AskpassError { #[error("not an askpass session")] NoSession, #[error("cancelled")] Cancelled, #[error("timed out")] TimedOut, #[error("I/O: {0}")] Io(String) }
  /// Client side (inside the `tabular` child that git started).
  pub fn run_client(dir: &Path, prompt: &str, timeout: Duration) -> Result<String, AskpassError>;
  pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(120);
  ```
  - `run_client` writes `req-<pid>-<nanos>.txt` (0600). It polls every 50 ms for `resp-<id>`, reads it, deletes it and deletes the request.
  - Cancel marker → `Cancelled`.
  - On unix it first checks that `dir` is owned by the current uid and has mode `0o700`; otherwise `NoSession`.
- [ ] **Step 1: Write failing tests** (temp dirs, threads):
  - `prompt_kind_classification`: one prompt per kind, including `"Are you sure you want to continue connecting (yes/no/[fingerprint])? "` → `HostKey`, and `"Enter passphrase for key '/Users/x/.ssh/id_ed25519': "` → `Passphrase`.
  - `round_trip_answer`: a thread runs `run_client(dir, "Password for 'https://x@h': ", 5 s)`. The main thread `poll`s until `Some`, asserts the kind is `Password`, then `answer(id, Some("s3cret"))` → the client returns `"s3cret"`, and the folder has no `resp-*`/`req-*` left.
  - `client_times_out_and_cancel_exits_nonzero`: timeout 200 ms with no answer → `TimedOut`. A second call answered with `None` → `Cancelled`.
  - `two_sessions_do_not_cross`: two sessions with two clients. Each answer reaches only its own client.
  - `rejects_world_readable_dir` (unix only): `chmod 0755` → `NoSession`.
- [ ] **Step 2:** `cargo test --lib git::askpass` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): file-based askpass protocol between git and Tabular`.

### Task 3: `tabular` acts as the askpass client

**Files:**
- Modify: `src/agent/cli.rs` (`try_run_from_args` :55-97; the check goes first)
- Test: `src/agent/cli.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: `askpass::run_client`, `CLIENT_TIMEOUT` (Task 2).
- Produces: `fn askpass_dir_from_env(v: Option<std::ffi::OsString>) -> Option<PathBuf>` (pure: `None` for unset or empty), and the branch:
  ```rust
  if let Some(dir) = askpass_dir_from_env(std::env::var_os("TABULAR_ASKPASS_DIR")) {
      let prompt = std::env::args().nth(1).unwrap_or_default();
      return Some(match crate::git::askpass::run_client(&dir, &prompt, CLIENT_TIMEOUT) {
          Ok(answer) => { println!("{answer}"); Ok(()) }
          Err(e) => Err(format!("askpass: {e}")),
      });
  }
  ```
  This runs before the `match` on arguments, because git passes the prompt as `argv[1]`. Without the env var it must never fall through to the GUI with a prompt as argument (that is the existing `_ => None` path, unchanged).
- [ ] **Step 1: Write failing test** `askpass_dir_from_env_cases`: `None` → `None`, `Some("")` → `None`, `Some("/tmp/x")` → `Some("/tmp/x")`.
- [ ] **Step 2:** `cargo test --lib agent::cli` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): answer git askpass prompts through the running Tabular`.

### Task 4: Interactive network runner and `NetCtx`

**Files:**
- Modify: `src/git/cli.rs` (new `run_network`), `src/git/ops.rs` (`fetch` :104, `pull` :117, `push` :144, `clone` :164), `src/git/history_ops.rs` (`net` :17 and its callers), `src/repo_scan.rs` (`clone_into` :255: extract `clone_args`)
- Test: `src/git/cli.rs`, `src/git/ops.rs`

**Interfaces:**
- Consumes: Tasks 1-2.
- Produces:
  ```rust
  pub enum NetEvent { Progress(Progress), Ask(AskRequest) }
  pub struct AskAnswer { pub id: String, pub value: Option<String> }
  /// Konteks operasi jaringan. `silent` = tanpa prompt dan tanpa progres (perilaku lama).
  pub struct NetCtx<'a> {
      pub cancel: &'a AtomicBool,
      pub events: Option<&'a mpsc::Sender<NetEvent>>,
      pub answers: Option<&'a mpsc::Receiver<AskAnswer>>,
      pub askpass_exe: Option<&'a Path>,   // std::env::current_exe(), resolved by the caller
  }
  impl<'a> NetCtx<'a> { pub fn silent(cancel: &'a AtomicBool) -> Self; }
  pub fn run_network(cwd: Option<&Path>, args: &[&str], ctx: &NetCtx) -> Result<Vec<u8>, GitError>;
  // repo_scan.rs
  pub fn clone_args(url: &str, dest: &Path) -> Result<Vec<String>, RepoScanError>; // validation now in clone_into
  ```
  - `run_network` adds `--progress` after the subcommand when `events` is set.
  - With `askpass_exe` + `answers` it creates an `AskpassSession`, passes its env plus `GIT_TERMINAL_PROMPT=0`, and keeps `GCM_INTERACTIVE=never`. Git still uses `GIT_ASKPASS` with terminal prompts off (`prompt.c`: askpass first, terminal fallback second).
  - `on_tick` does two things: `session.poll()` → `events.send(Ask)`, and `answers.try_recv()` → `session.answer`.
  - It forwards `stderr_lines` through `progress::parse_line` → `events.send(Progress)`.
  - `ops::fetch/pull/push/clone` and `history_ops::net` take `ctx: &NetCtx` in place of `cancel: &AtomicBool`. Callers that do not prompt pass `NetCtx::silent(cancel)`.
  - `ops::clone` uses `repo_scan::clone_args` plus `run_network`, so it keeps the URL validation and the `--` separator. `repo_scan::clone_into` (used by repo setup) stays silent.
- [ ] **Step 1: Write failing tests:**
  - `clone_with_progress_events`: clone a local `temp_repo` (`file://` URL) with an events channel → `Ok`, and at least one `NetEvent::Progress` arrives, or the test logs and passes when git prints no progress for local clones. Use `--no-local` to force the pack protocol.
  - `askpass_env_debug_has_no_answer`: `format!("{:?}", session.env(..))` does not contain a test answer that was sent through `answer()`. The env never holds answers; this pins that.
  - `pull_keeps_local_changes` (`ops.rs:306`) still passes with `NetCtx::silent(&cli::NEVER)`.
- [ ] **Step 2:** `cargo test --lib git::` → FAIL (compile errors in the callers are expected until Step 3).
- [ ] **Step 3:** Implement. Update every caller (`cargo check` lists them: `git_jobs.rs` fetch/pull/push/clone, `git_graph_jobs.rs` push_branch/pull_into/fetch_into/fetch/push_tag/delete_remote_*/remote_prune, `review/local.rs`). For now all of them pass `NetCtx::silent`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): network runner with askpass and progress events`.

### Task 5: Dialog, progress bar and wiring for user-started operations

**Files:**
- Create: `src/window_egui/git_askpass_dialog.rs` (`mod git_askpass_dialog;`)
- Modify: `src/window_egui/git_jobs.rs` (`RepoUi` :270 gains `progress: Option<Progress>`, `ask: Option<PendingAsk>`, `answer_tx: Option<mpsc::Sender<AskAnswer>>`; `JobResult` :363 gains `Net { key: Option<String>, event: NetEvent }`; new `run_net_op` next to `run_op` :1105; `fetch`/`pull`/`push` :1188-1224 and `start_clone` :1283 use it; `apply` :2221; clear `progress`/`ask`/`answer_tx` in the `Op` and `Cloned` arms), `src/window_egui/git_graph_jobs.rs` (network dialogs: PushBranch, PullInto, FetchInto, PushTag, DeleteRemote*, remote fetch/prune → `run_net_op`), `src/window_egui/git_sidebar.rs` (`render_repo_header` :298: progress row; `render_dialogs` :1435: call `git_askpass_dialog::render`), `GitSettings` (`src/git/repos.rs:102`: `#[serde(default = "default_true")] pub in_app_credentials: bool`)
- Test: `src/window_egui/git_jobs.rs`

**Interfaces:**
- Produces:
  ```rust
  pub struct PendingAsk { pub key: Option<String>, pub req: AskRequest, pub input: String }
  /// Seperti run_op, tetapi `op` menerima NetCtx dengan prompt dan progres bila `in_app_credentials` aktif.
  pub fn run_net_op(t: &mut Tabular, key: &str, label: &str, op: impl FnOnce(&Path, &NetCtx) -> Result<String, GitError> + Send + 'static);
  pub fn answer_ask(t: &mut Tabular, key: Option<&str>, value: Option<String>); // sends, then overwrites the input string with zero bytes before dropping
  ```
  - The job thread creates `(events_tx, events_rx)` and forwards each event as `JobResult::Net` over `git.tx` from its own forwarding loop. `answer_tx` is stored in `RepoUi`. The clone (no key) uses `GitUiState::clone_answer_tx`.
  - The executable comes from `std::env::current_exe()` at job start. If that fails, `askpass_exe = None` and the operation behaves as today.
- Dialog: modal with `render_modal_header` and title "Sign in to {host}". Host is parsed from the prompt URL; otherwise "Git needs your input".
  - Prompt text in muted small font.
  - Password and passphrase use a `TextEdit::singleline(..).password(true)`. Username uses a plain field.
  - Buttons "Cancel" and a primary "Continue". Enter submits.
  - HostKey shows the full prompt in monospace plus "Trust and connect" (answers `"yes"`) and "Cancel".
  - Footer note: "Tabular passes this to git only and does not save it. Your git credential helper may remember it."
- Progress row under the repo header while `busy`: `ProgressBar` with `percent / 100` (indeterminate spinner when `None`), the phase text, and a `ICON_CLOSE` "Cancel" icon button that calls `cancel_op`. The clone dialog shows the same row.
- [ ] **Step 1: Write failing tests:**
  - `net_event_updates_repo_progress`: `apply(t, JobResult::Net { key: Some(k), event: Progress(..) })` → `t.git.ui(k).progress` is set. `Ask(..)` → `ask` is set.
  - `answer_clears_pending_and_input`: after `answer_ask`, `ask` is `None` and the channel received the value.
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement, including the Preferences > Git checkbox "Ask for credentials in Tabular" (`git_prefs.rs::render` :87). When off, `run_net_op` passes `NetCtx` with events (progress) but no askpass.
- [ ] **Step 4:** → PASS. Manual check: push to an HTTPS remote with no stored credential → the dialog asks, the push succeeds. An SSH key with a passphrase → passphrase dialog. Cancel → "Push failed: … needs credentials". The progress bar moves during a large clone, and Cancel stops it.
- [ ] **Step 5:** Commit `feat(git-ui): sign-in dialog and progress for fetch, pull, push and clone`.

### Task 6: Docs, ADR, secret check

**Files:**
- Create: `docs/adr/0016-git-askpass.md`
- Modify: `docs/GIT_CLIENT.md` (replace the paragraph "Git never prompts inside Tabular…" in "Branches and history"), `docs/WHATS_NEW.md`, `AGENTS.md` (Git client row: one clause "askpass via `tabular` itself, `src/git/askpass.rs`")
- Test: `grep` check below

**Interfaces:** none.
- ADR 0016 records:
  - why file-based IPC (works on macOS, Linux and Windows without sockets or pipes, and the folder is private per operation);
  - the env vars that are set;
  - that user-started operations only prompt;
  - the threat model: same-user processes could read the 0700 folder, which is the same exposure as git's own credential cache;
  - that answers are never stored.
- [ ] **Step 1:** Write the docs and the ADR.
- [ ] **Step 2:** `grep -rn "log::.*answer\|log::.*passphrase\|log::.*password" src/git src/window_egui/git_*.rs` → no hits that print a value.
- [ ] **Step 3:** Full gate: clippy, fmt, `cargo test`.
- [ ] **Step 4:** Commit `docs(git): in-app credential prompts and progress`.

## Deferred

- **Prompts for background git calls** (status refresh, Merge Review insights fetch). These must never pop up a dialog unasked.
- **Storing credentials in the OS keychain from Tabular.** The user's git credential helper already does this (git runs `credential approve` after success). Tabular storing them too would mean a second copy.
- **GPG/SSH commit-signing passphrases** (`gpg-agent` pinentry is outside git's askpass).
