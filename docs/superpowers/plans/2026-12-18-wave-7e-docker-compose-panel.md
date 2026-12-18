# Wave 7E: Docker / Compose Panel (outline)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: outline.** Decisions, interfaces and test names are fixed here; before execution, expand each task with `superpowers:writing-plans` into the step format of Wave 7A-7D (failing test → run → implement → run → commit).

**Goal:** A Docker panel per project: list the containers of the project's compose files and all running containers, start/stop/restart, tail logs (handed to the Log Viewer, Wave 7F), and "Open connection" on a database container, reusing the connection that `repo_setup` already created for it.

**Architecture:** Headless `src/docker/` runs the `docker` CLI as a child process (same pattern as `src/git/cli.rs:21` `run`: no prompt, timeout, cancel flag, `CREATE_NO_WINDOW` on Windows like `src/driver_api/sidecar.rs:139`) and parses its JSON output. Compose files come from `repo_setup::compose` (`is_compose_file` :12, `parse` :56 → `ComposeInfo { databases: Vec<ComposeDb>, apps }`). UI `src/window_egui/docker_ui.rs`: a sidebar panel of the activity bar (`src/window_egui/activity_bar.rs`) or, if the activity bar work is not merged yet, a special tab "Docker: <project>". All calls run in background jobs (`spawn_then_once`).

**Tech Stack:** `docker` CLI ≥ 20.10 (`--format json`), `docker compose` v2. No new crate (`bollard` rejected: it pulls hyper/tower clients and the Docker API version matrix, the CLI already handles contexts, Desktop, Colima and Podman's docker shim).

**Spec:** roadmap §4 row 4: "**Panel Docker / Compose** (container, log, start/stop, buka koneksi ke DB di container) | `repo_setup` sudah membaca compose; langkah alami berikutnya | M".

## Decisions

- D1 Desktop only (`cfg(not(any(ios, android)))`); a missing `docker` binary or a stopped daemon is a state in the panel ("Docker is not running"), not an error toast loop.
- D2 Project scope = compose files under the project's cloned repos (`t.git.repos` with `path` and `in_project`), found by a shallow walk (max depth 3) using `is_compose_file`; plus an "All containers" section.
- D3 Write actions (stop, restart, `compose down`) use `style::confirm_dialog_with` (`Neutral` for start/restart, `Destructive` for `down`/`rm`). `down -v` (volumes) is never offered in v1.
- D4 "Open connection": match `ComposeDb.dsn` against existing connections by host+port+database first (memory note "reuse, never duplicate"); only if none exists, create one through the same path `repo_setup_jobs.rs` uses.

## Review Focus

1. Docker not installed / daemon down / permission denied on the socket → a clear panel state with a Retry button; no repeated toasts.
2. Compose project names with `${VAR:-default}` and `.env` beside the file resolve like `repo_setup` does (`compose::parse(text, vars)`).
3. Long-running `docker` calls (pulling images on `up`) never block the UI and can be cancelled.
4. "Open connection" on an unpublished DB port (`ComposeDb.published == false`) explains the port is only reachable inside the Docker network instead of creating a broken connection.
5. Podman or Colima `docker` shims that print slightly different JSON (missing fields) do not crash parsing (`#[serde(default)]` everywhere).

## Tasks (outline)

1. **`docker::cli` runner + availability probe.** `pub fn run(args: &[&str], cwd: Option<&Path>, cancel: &AtomicBool, timeout: Duration) -> Result<String, DockerError>`; `pub fn probe() -> DockerStatus { NotInstalled, DaemonDown(String), Ready { version } }`. Tests with a fake binary path injected (`DOCKER_BIN` override in tests only): `probe_reports_not_installed`, `nonzero_exit_is_error_with_stderr`.
2. **Parsers.** `ps --all --format json` (one JSON object per line) → `Vec<Container { id, name, image, state, status, ports, compose_project, compose_service }>`; `compose ls --format json`; `compose -f <file> ps --format json`. Fixture tests per format, including Podman-style output: `parses_ps_lines`, `parses_compose_ps_with_missing_fields`.
3. **Project discovery.** `pub fn compose_files(repo_roots: &[PathBuf]) -> Vec<ComposeFile { path, project_name, info: ComposeInfo }>` using `repo_setup::compose`. Tests: `finds_compose_files_depth_3`, `skips_example_files`.
4. **Actions.** `start|stop|restart <id>`, `compose -f <file> up -d|stop|down`, `logs --tail 500 --timestamps <id>` (one-shot) and a follow-mode reader thread handing lines to the Log Viewer source API (Wave 7F `LogSource::Container`). Tests: argument builders `action_args_are_exact`.
5. **UI panel.** Per compose file a group with services (state pill via `style::Tone`), buttons (icons `ICON_DOCKER`, `ICON_PLAY_ARROW`, `ICON_STOP`, `ICON_REFRESH`), refresh every 5 s while visible (background job, `spawn_then_once` key `docker:<project>`). Tests: `panel_refresh_is_single_flight`.
6. **Open connection.** `pub fn match_connection(db: &ComposeDb, conns: &[ConnectionConfig]) -> Option<i64>` (host `localhost`/`127.0.0.1` equivalence, port, database). Tests: `reuses_existing_connection`, `unpublished_port_is_explained`.
7. **Menu, palette, docs.** View > Docker (`"View: Docker"`), palette entry, `docs/USER_GUIDE.md`, `AGENTS.md` row, What's New.

## Left for later

Exec shell into a container (opens a Wave 7B terminal with `docker exec -it`), image list and prune, Kubernetes.
