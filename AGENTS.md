# Working on Tabular with an AI coding agent

This file is read by Claude Code, Codex, Cursor and similar tools. Keep it short and factual.

## What this is

Tabular is a native desktop SQL/NoSQL client in Rust (`eframe`/`egui`), single crate, about
320k lines. Drivers: PostgreSQL, MySQL, SQLite, SQL Server, Redis, MongoDB. It also ships an
MCP server for agents (`tabular mcp`, see `docs/MCP.md`).

## Commands

```bash
cargo check                                     # fast compile check
cargo clippy --all-targets -- -D warnings       # CI gate, must be clean
cargo clippy --all-targets --features collab -- -D warnings
cargo fmt --all --check                         # CI gate (whole tree is formatted)
cargo test                                      # unit + integration tests
cargo test --lib agent::                        # only the agent / MCP layer
cargo run -- mcp --print-config                 # MCP config snippet
```

CI runs on ubuntu, macos and windows (`.github/workflows/rust.yml`), plus `cargo audit`,
`cargo deny` and a `drivers` job that runs `src/connection/live_db_tests.rs` against real
PostgreSQL and MySQL services (set `TABULAR_TEST_PG_URL` / `TABULAR_TEST_MYSQL_URL` to run them
locally). Windows failures do not block yet.

## Layout

| Area | Path | Notes |
|---|---|---|
| Entrypoint | `src/lib.rs` (`run()`), `src/main.rs` | CLI dispatch happens before eframe starts |
| App state / UI | `src/window_egui/` (`Tabular` struct in `app_impl.rs`) | Most GUI functions take `&mut Tabular` |
| Editor | `src/editor*.rs`, `src/query_tools/` | Statement parser, formatter, lints |
| Connections & execution | `src/connection/` | `pool.rs` builds pools (SSH/TLS), `execute.rs` runs `QueryJob`s |
| Drivers | `src/driver_*.rs` | Per-database metadata fetching |
| Local cache | `connections.db` (SQLite) via `src/sidebar_database.rs`, `src/cache_data.rs` | Tables: `connections`, `table_cache`, `column_cache`, `foreign_key_cache`, `query_history` |
| Secrets | `src/secrets.rs` | OS keychain, encrypted-file fallback; failures queue a `SecretNotice` the UI shows |
| Runtime | `src/runtime.rs` | The one tokio runtime: `shared()`, `block_on()` (safe from any context), `spawn()` |
| Execution safety | `src/connection_safety.rs` | Per-connection Safety mode (Standard / Confirm all writes / Read-only); `assess()` uses the agent classifier |
| Split view | `src/window_egui/split_view.rs` | Main pane is `active_tab_index`; the right pane holds one pane-capable tab (HTTP, diagram, Git, Compare, Tests, Audit, Mock Server, File Viewer except tables) by `QueryTab::id` in `Tabular::split`; keys go to the focused pane only; saved in the session as `SessionSnapshot::split` (format stays v2) |
| Menu bar | `src/window_egui/app_menu.rs` | Menu bar entries map to command-palette keys run by `editor::execute_command` |
| macOS title bar | `src/window_chrome/` (geometry + AppKit), menu bar in `src/window_egui/app_menu.rs` | Full-size content view; traffic lights centred in the 38 pt menu row each frame (root viewport only); empty header space drags the window, double-click follows System Settings; ported from fastframe-titlebar (MIT) |
| AI assistant (in-app) | `src/ai_assistant.rs`, `src/vector_index.rs`, `src/window_egui/ai_context_jobs.rs` | Local feature-hash embeddings via sqlite-vec. Each chat turn adds a context bundle (FKs/indexes, API endpoints, business processes, notes, code + git, past queries) built in a background thread by `agent::context`; see `docs/MCP.md` "Context sent with each question", ADR 0008 |
| Engram memory | `src/engram.rs` (headless client, recall, outbox recorder), `src/window_egui/engram_{hooks,settings}.rs` | Local personal memory at `127.0.0.1:7878` (token from Engram's `connection.json`). Each AI chat turn recalls memories in the context thread; important events (chat, DDL, DML summaries without values, connections, projects, tests, git, transfers, saved memories) go through `engram::record` → `<data dir>/engram_outbox/` → batched `remember`. Settings in `<data dir>/engram.json`; Tools > Engram Memory |
| Agent / MCP layer | `src/agent/` | Headless; must never depend on `window_egui`. `context.rs` = `table_context` tool and the chat context bundle |
| Sync / collab | `src/sync/` | E2E encrypted vault; `collab` feature is optional |
| Plugins | `src/plugin_runtime/` | Wasm plugins via `wasmi` |
| Import / export / transfer | `src/data_transfer/` (headless), `src/window_egui/transfer_*.rs` (UI) | File formats, encrypted exports, Data Files workspace (SQLite, `data_files.sqlite`), table transfer, data compare; see `docs/DATA_TRANSFER.md` |
| Schema Compare | `src/schema_compare/` (headless: model, `catalog_sql`, `fetch`, `diff`, `script`, `apply`), `src/window_egui/schema_compare_{ui,jobs}.rs` | Database > Schema Compare: tables, columns, PK, indexes, FKs, checks, views, routines, triggers; forward script in dependency order, rollback = forward script of the reverse diff with data-loss warnings; drops off by default; cross-engine definitions become `-- manual:`; apply goes through `connection_safety::assess` (`apply::preflight`/`check`), drops need type-to-confirm; replaces the old Schema Diff dialog (palette key kept as alias); see `docs/DATA_TRANSFER.md`, ADR 0017 |
| Project migrations | `src/migrations/` (headless: `files`, `history`, `status`, `run`, `from_compare`), `src/migrate_cli.rs` (`tabular migrate`), `src/window_egui/migrations_ui.rs` | Project > Migrations: numbered `000001_name.up.sql`/`.down.sql` in `<query folder>/<project folder>/Migrations`; applied versions in `tabular_schema_migrations` in the target DB (status never creates it); checksum change and `dirty` (MySQL failed halfway) block runs until resolved explicitly; every statement incl. history DDL/DML goes through `schema_compare::apply::preflight`/`check`, re-checked in `run::execute`; `DELIMITER` rejected; Schema Compare "Save as Migration…"; see `docs/PROJECTS.md`, ADR 0019 |

| HTTP import/export | `src/http_import/` (headless), `src/window_egui/http_import_ui.rs` (jobs, dialogs) | OpenAPI 3 / Swagger 2 / Insomnia / HAR / Postman import (`import_any_detected`), OpenAPI re-sync (`HttpWorkspace::openapi_source`, matched by method + route), Postman v2.1 and OpenAPI 3 export; imports blank literal secrets and never replace a collection; see `docs/HTTP_API_REPOSITORY.md` "Import and export" |
| Multi-source comparison | `src/data_transfer/multi_compare*.rs`, `mongo_source.rs` (headless), `src/window_egui/multi_compare_{ui,jobs}.rs` | Sidebar DBs > Comp; N queries on different connections (incl. MongoDB JSON queries), `${var}` substitution, only differing keys shown; runs as a background job (`TaskOwner::Compare`); stored in `multi_compare_saved`; see `docs/DATA_TRANSFER.md`, ADR 0005 |
| Repository setup | `src/repo_setup/` (headless discovery), `src/window_egui/repo_setup_jobs.rs` (apply + background watcher) | Git folder → project, connections from `.env`/compose/framework config, API folder per service, diagram group per service; personal store `repo_setups.json`; see `docs/REPO_SETUP.md`, ADR 0004 |
| HTTP send core | `src/http_send.rs`, `src/http_client_config.rs`, `src/http_cookies.rs`, `src/http_timing.rs`, `src/window_egui/{http_client_prefs,http_cookies_ui}.rs` | One client per send from `ClientSettings` (`<data dir>/http_client.json`, proxy password in secrets): timeout, proxy, redirects, per-host TLS/client cert; `SendContext`/`send_with`, `send_blocking` reads settings from disk; jar per collection (`HttpNet` on `Tabular`), persisted in secrets only with "Keep cookies"; suites have no jar; body capped at 50 MB; DNS/connect/TTFB/download timing; see `docs/HTTP_API_REPOSITORY.md` |
| HTTP auth | `src/http_auth/` (headless: `sign.rs` JWT HS*/RS*/ES* via `ring`, OAuth 1.0, AWS; `oauth2.rs` client credentials/password; `oauth2_code.rs` PKCE, loopback callback, code exchange, refresh), `src/window_egui/http_oauth_jobs.rs` (sign-in job, token write-back), `src/http_code_export.rs` (Copy as Code) | `http_auth::execute` refreshes OAuth 2.0 tokens (30 s before expiry, once on 401) and returns `Executed::oauth_update`, written back to the tab or the folder/collection the auth is inherited from; refresh tokens and sign-in access tokens go to the secret store, collection files hold the sentinel (`http_collection::protect_oauth_tokens`); the callback listener binds loopback only and checks `state`; Copy as Code writes `YOUR_...` placeholders unless `SecretMode::Inline`; see `docs/HTTP_API_REPOSITORY.md` "Authentication" |
| REST client variables and scripts | `src/http_vars.rs` (dynamic `{{$uuid}}` etc.), `src/http_script.rs` (headless: `RequestScript` before/extract/checks, `run_before`/`run_after`, `RuntimeVars` session variables keyed by collection + environment), `src/window_egui/http_rules_ui.rs` (row editors shared with the suite step editor) | Declarative, no JS engine (ADR 0016); session values live in memory only, never on disk, in sync or sent to the AI; suite runner ignores request scripts; see `docs/HTTP_API_REPOSITORY.md` "Variables and request scripts" |
| REST client response tools | `src/http_history.rs`, `src/http_response_diff.rs`, `src/http_preview.rs` (headless), `src/data_table/json_tree.rs` (tree widget shared with the cell inspector), `src/window_egui/{http_history_jobs,http_diff_ui,http_preview_ui}.rs` | Last 20 responses per saved request in `<data dir>/http_history/<request id>.json`, masked (`redact_headers`/`redact_url`/`redact_body`, body capped at 1 MB) and read/written in background jobs; drafts keep history in memory; diff sorts JSON keys; JSON tree only for bodies ≤ 10 MB, parsed in the send thread; image/SVG decoded off the UI thread; HTML shown as text, "Open in Browser" only on click; see `docs/HTTP_API_REPOSITORY.md` "Response history, diff and preview" |
| Integration testing | `src/http_tests.rs` (model, runner, cleanup, lint, concurrent bursts), `src/http_test_db.rs` (database steps: `{{x}}` → bound parameters, query targets, executor), `src/agent/bound_query.rs` (read-only parameterized SELECT per driver), `src/http_test_report.rs` (ISTQB/ISO 29119 stats, HTML/MD/JUnit/JSON), `src/http_test_findings.rs` ("What to fix": failures grouped per cause with owner and fix action), `src/business_flows.rs` and `src/http_test_repo_plan.rs` (AI reads the repo into business flows, server/login checks), `src/http_test_quick.rs` (Quick test: login detection, sign-in step and probe, area filter, smoke steps), `src/http_test_cli.rs` (`tabular test`; `export` and `run --file` portable suites via `src/http_test_portable.rs`, no data dir), `src/openapi_spec.rs` (shared OpenAPI document layer: `load_document`, `resolve_ref`, `dialect`, `server_urls`; also used by `src/http_import/`, ADR 0051) + `src/http_test_contract.rs` (contract checks per response and coverage), `src/http_test_jsonpath.rs` (JSONPath RFC 9535 subset for targets/extracts), `src/json_schema_check.rs` (headless JSON Schema 2020-12/OpenAPI 3.0 validator for `matches schema`), `src/http_test_control.rs` (`skip_if` conditions and retry policy), `src/http_test_load.rs` (load profiles on read-only steps, engine, `load:` targets; never on Production, only with `RunScope::include_load`, ADR 0052), `src/http_test_data.rs` (CSV/JSON data sets, one run per row, row values masked as `{{column}}` in results), `src/window_egui/integration_test_*.rs` (tab, jobs, `integration_test_quick.rs` form, `integration_test_extras.rs` data set window and conditions/retry editors) | Project-scoped suites of ordered HTTP steps with phases (setup/test/cleanup) and groups; cleanup always runs; database steps never splice values into SQL and refuse non-SELECT on every access level; the login password never goes to the AI (only `{{login_password}}`); see `docs/HTTP_API_REPOSITORY.md`, ADR 0006, ADR 0012, ADR 0050 |

| Mock server | `src/mock_server/` (headless: `routes`, `respond`; desktop: hyper `server`, `cli`), `src/openapi_examples.rs`, `src/window_egui/mock_server_ui.rs` | Collection requests + `SavedRequest::examples` (Save response as example, OpenAPI import) → local HTTP mock; binds 127.0.0.1 by default, LAN only by explicit unremembered choice; never auto-started, restored tab is stopped; handles in `Tabular::mock_servers`, dropped on tab close and app exit; 10 MB request cap; `X-Mock-Example`/`?__example=`/`X-Mock-Status`; `tabular mock`; see `docs/HTTP_API_REPOSITORY.md` "Mock server", ADR 0060 |
| API docs | `src/api_docs/` (headless: `model`, `redact`, `markdown`, `html`, `pdf`, `cli`), `src/pdf_writer.rs` (shared with Security Audit), `src/window_egui/api_docs_ui.rs` | Project collection + saved examples + business flows → HTML/Markdown/PDF/JSON; one `ApiDoc` for every format; secrets never printed, only `redact.rs` decides (auth type only, secret headers/keys/userinfo `<redacted>`, non-secret env values only, keychain never read); single self-contained HTML without JS; Project > API Documentation…, collection context menu, `tabular docs`; see `docs/HTTP_API_REPOSITORY.md` "API documentation", ADR 0061 |
| Business flows | `src/business_flows.rs` (headless store `<data dir>/business_flows/<project id>.json`, method+path resolution), `src/http_test_repo_plan.rs` (AI proposal job), `SharedProject::business_flows` in `src/sync/sync_projects.rs` | Project-owned flows found by AI from the repo, chosen in Quick test (`QuickSetup::flow_ids`); synced with the shared project, newest whole set wins (`updated_at`); never holds passwords or tokens; menu Project > Quick Test from Repository (AI); see `docs/HTTP_API_REPOSITORY.md`, ADR 0013 |
| Terminal query/schema/export | `src/agent/query_cli.rs` (`tabular query`, `tabular schema`, `tabular export`) | Saved connections, agent client `tabular-cli`: same access level, Safety mode, approval queue and activity log as MCP; output via `data_transfer::formats`; see `docs/PLATFORM_INTEGRATION.md` |
| Project Home and trail | `src/project_home.rs`, `src/agent/trail.rs` (headless), `src/window_egui/{project_home_ui,trail_ui}.rs` | Project > Project Home: one tab per project with connections, repos, suites and last runs, last audit, failing data checks, untested endpoints, recent activity; loaded in the background and stored per project id. Trail window from a table (sidebar menu, Project > Table Trail) or an endpoint (APIs sidebar menu): endpoints, tests (HTTP and DB steps), redacted code from linked repos only. `agent::context::endpoints_for_tables` is shared with the chat context; see `docs/PROJECT_HOME.md` |
| Dev Toolbox | `src/dev_tools/` (headless), `src/window_egui/dev_toolbox_ui.rs` | Offline JWT/Base64/URL/hash/UUID/timestamp/regex/JSON-YAML/cron; inputs never saved to the session (`SessionTabKind::DevToolbox` holds only the tool key); not pane-capable |
| Terminal | `src/terminal/` (headless: `session` PTY + reader/writer threads, `keys`, `screen`, `launch`), `src/window_egui/terminal_ui.rs` | Desktop only (`cfg(not(any(ios, android)))`); portable-pty + vt100 (MIT); bottom panel, sessions per project; cwd = first cloned repo of the active project, else home; `TABULAR_DATA_DIR` and the app's bin dir are passed to the shell; while focused only Quick Open and Toggle Terminal stay global (`keymap::allowed_while_terminal_focused`); children are killed on close and on quit (`session::shutdown_all`); only the panel height is saved |
| Log viewer | `src/log_view/` (headless: `parse` levels/ANSI, `buffer` ring of `MAX_LINES` 200k with stable `seq` + `Filter`/`Matcher`, `source` polling tail + `read_earlier`, `links` stack-trace locations + `RepoIndex`), `src/window_egui/log_viewer_ui.rs` | File > Open Log File…, File Viewer "Open as Log"; reads the last 10 MB, follows rotation (inode / creation time) and truncation every 500 ms, tail stops when the tab (last `Arc` of its state) drops; filter runs in a thread with a generation counter; links resolve by longest path suffix against the active project's repos + the log's git root, never stat in render; `open_stream(t, key, name, TailHandle::from_parts(rx, stop))` for container logs (7E); `file_viewer_ui::open_path_at` jumps to a line; session saves only the file path; ADR 0070 |
| Welcome / in-app help | `src/window_egui/welcome_ui.rs`, `src/in_app_docs.rs` (headless), `docs/WHATS_NEW.md`, `docs/USER_GUIDE.md` | Welcome tab (Help > Welcome; opened at startup when there is no session to restore, never saved to the session); What's New opens once after an upgrade (`last_seen_version`); bundled guides are written to `<data dir>/help/<version>/` and open in the File Viewer. Add a `## <version>` section to `docs/WHATS_NEW.md` for each release |
| Data checks | `src/data_checks.rs` (headless model, runner, reports, schedule), `src/data_check_cli.rs` (`tabular check`), `src/agent/test_tools.rs` (MCP test/check tools), `src/window_egui/data_health_ui.rs` (Project > Data Health) | Read-only invariant queries per project that must return no rows; stored in `data_checks/<project id>.json` |
| Security Audit | `src/security_audit/` (headless: model, store, db_facts, db_checks, api, code, ai, code_ai, run, report, pdf), `src/agent/audit_tools.rs` (fact collector), `src/security_audit_cli.rs` (`tabular audit`), `src/window_egui/security_audit_ui.rs` (Project > Security Audit) | Read-only checks of a project's databases, REST API and source code; rules decide the verdict, the AI reviews and suggests (code: read-only agent in a private copy of the last commit, never in the user's folder); no secret, row value or response body reaches the AI, the saved run or the report; one `ReportDoc` renders PDF (own writer, standard fonts), Markdown, HTML, JSON; MCP `run_security_audit`; see `docs/SECURITY_AUDIT.md`, ADR 0015 |
| PDF writer | `src/pdf_writer.rs` (headless) | The one PDF writer: standard fonts (WinAnsi), `Layout` headings/bullets/tables, `stamp_header_footer`, image XObjects (`PdfImage`, `Op::Image`) and per-page sizes (`Page::size`); used by Security Audit, API docs and diagram/data dictionary exports. Do not add a second writer |
| Data dictionary | `src/data_dictionary.rs` (headless), job in `src/window_egui/diagram_file_jobs.rs` | Built from the open diagram (`DictionaryDoc`, no database call); Markdown/HTML/PDF through `src/pdf_writer.rs`, format from the extension; linked-database tables left out, subset tabs labelled; only connection name + database, never `ConnectionConfig` fields; Diagram > Data Dictionary… |
| Diagram export/import | `src/diagram_export.rs`, `src/diagram_dbml.rs`, `src/diagram_ddl_import.rs` (headless), `src/window_egui/diagram_file_jobs.rs` | PNG/PDF from the SVG writer (resvg raster, 8192 px cap; PDF via `pdf_writer`), DBML export/import, SQL DDL import parsed with sqlparser and never run; file I/O in background jobs, imports capped at 20 MB |
| Live query diagnostics | `src/query_diagnostics/` (headless: syntax, schema, `lint.rs` style/index lints, `explain.rs` code registry, server-message locate, Mongo, Redis), `src/connection/validate.rs` (prepare without execution), `src/window_egui/diagnostics_{jobs,ui}.rs`, `src/window_egui/editor_info_card.rs` (shared card renderer) | Squiggles, gutter marks, Problems list, quick fixes while typing; hover card (sticky `Area`, Cmd+Shift+Space) with code, explanation, example, related spans and fix buttons; every `DiagCode` needs an `explain.rs` entry and a `### <ID>` heading in the docs (tested); local checks use the autocomplete analyzer and cached schema, server checks prepare statements on idle pool connections (not on Production by default; MsSQL via `SET NOEXEC ON`); see `docs/QUERY_DIAGNOSTICS.md`, ADR 0009, ADR 0011 |
| File Viewer | `src/file_viewer/` (headless: type detection, language map, image/SVG/PDF decode), `src/syntax_code.rs`, `src/window_egui/file_viewer_{ui,jobs}.rs` | Opens images, SVG, PDF (`pdf` feature, hayro), Markdown, CSV/XLSX (result grid), source code and config in a tab; Cmd+S saves keeping CRLF/BOM; entry points: File > Open File…, drag and drop, Git sidebar > Files; see `docs/FILE_VIEWER.md`, ADR 0007 |
| Harness History | `src/history_harness/` (headless: analysis, file format and merge, AI prompts and validation), `src/window_egui/history_harness_ui.rs` (window + background jobs), `src/agent/frequent_queries.rs` (MCP `list_frequent_queries`) | Frequent queries from `query_stats` + `query_history` grouped per table cluster (joins merge tables, max 6 per file), documented by the active AI (it returns labels per query id, never SQL), plus recommendations from table, project or Git; saved as merged `.sql` files in `<project query folder>/Harness History/`; View > Harness History; see `docs/HISTORY_HARNESS.md`, ADR 0010 |
| Git client | `src/git/` (headless), `src/window_egui/git_*.rs` (UI) | Runs the `git` CLI; Merge Review calls GitHub/GitLab REST; repo list merges diagram groups, HTTP API folders, projects and `git_repos.json` by normalized git URL. Sidebar state is per repository (`RepoUi`, keyed by repo key); Git Graph lane layout is pure in `git/graph.rs`, its tab data lives in `GitUiState::graphs`. Merge Review checks are headless in `git/review/{local,sql_in_diff,api_impact,insights}.rs` (+ `agent/schema_snapshot.rs`), run as one job per MR tab and render in `window_egui/git_review_insights.rs`; only Claude Code / Gemini CLI review agents read the MR code, in a per-run worktree under `<temp>/tabular-review-worktrees/` with agent instruction files stripped and read-only tools, removed by the review thread (swept at start). User-started fetch/pull/push/clone ask for credentials through askpass via `tabular` itself (`src/git/askpass.rs`: loopback socket + per-operation token, answers never stored; network git runs in its own process group, killed on cancel and by `cli::shutdown_network` on quit); see `docs/GIT_CLIENT.md`, ADR 0014, ADR 0030 |

## Conventions

- Code comments and doc comments are written in **Bahasa Indonesia**; UI strings and
  user-facing docs are in **English**.
- Errors: `thiserror` enums per domain (`QueryExecutionError`, `AgentError`). Do not
  `unwrap()` on I/O or network paths.
- Logging: `log::{debug,info,warn,error}!` with a bracket tag, e.g. `log::warn!("[AGENT] ...")`.
- Headless code (anything an agent or a test calls) takes plain data (`&ConnectionConfig`,
  `&SqlitePool`), never `&mut Tabular`. See `src/export_import_all.rs::export_all_data_payload`
  and `src/agent/core.rs` for the pattern.
- Tests: unit tests inline under `#[cfg(test)]`; integration tests in `tests/`. SQLite
  in-memory pools are the preferred fixture (see `src/connection/execute.rs` tests).
- Lints allowed globally: `collapsible_if`, `too_many_arguments`, `type_complexity`. Everything
  else must pass `clippy -D warnings`.
- Never serialize `ConnectionConfig` towards an agent or a network peer; it carries secrets.
- Never report a failed write as success: no in-memory fallback for a save that failed. Use a
  toast (`toasts.error`, `error_once`) or, from headless/background code,
  `persist_notice::report`.
- One tokio runtime per process: `crate::runtime`. `clippy.toml` forbids `Runtime::new` and
  runtime builders outside the CLI entry points and tests.
- No network or database call from a render path: start a background job and render a
  placeholder (pattern: `window_egui/folder_fetch_jobs.rs`, `query_jobs.rs`, or
  `Tabular::spawn_then` in `window_egui/ui_tasks.rs`, which applies the result by tab id).
  `tests/no_block_on_in_ui.rs` fails when a file gains a `block_on` call; lower
  `tests/block_on_baseline.txt` when you remove one.
- SQL statement splitting goes through `connection::sql::split_sql_segments`/`split_sql_spans`;
  identifier quoting through `schema_objects::sql::{quote_ident, quote_qualified}`.
- Destructive confirmations use `style::confirm_dialog`; overwrites of a whole database use
  `style::type_to_confirm`. New SQL execution paths must respect `connection_safety::assess`.
- Design tokens: new UI code takes spacing, text size and radius from `style::tokens` (`SPACE_*`, `TEXT_*`, `ICON_*`, `RADIUS_*`) and status colours from `style::Tone` / `style::tone_color`, not literals.
- UI strings stay English (`tests/ui_english_strings.rs`); use `egui_icons::icons::ICON_*`, not
  emoji, for icons (`tests/ui_glyph_coverage.rs`). New user-facing features get a menu bar entry
  (and so a palette command).

## Things that bite

- `libsqlite3-sys` is 0.40 with `bundled` (must stay in sqlx-sqlite's accepted range, <0.41 for
  sqlx 0.9.1); `sqlite-vec` links against it. Do not add a second SQLite.
- `mssql-client` is pre-1.0 and pinned to 0.20.x. Its TLS is rustls (TLS 1.2+ only), so legacy
  SQL Server needs `MssqlEncryption::Disabled` (`no_tls`). MsSQL options live in `plugin_options`
  (`DatabaseType::has_stored_options`); every `connect_mssql`/`mssql_config` call must pass
  `MssqlOptions::from_connection`. Do not emit `OFFSET/FETCH` for MsSQL without checking
  `driver_mssql::is_legacy_server` (or use `TOP`/`ROW_NUMBER()`; the `__tabular_rn` column is
  stripped by the driver).
- iOS builds the crate as a `staticlib`; gate anything that needs stdio, processes or
  file dialogs with `#[cfg(not(target_os = "ios"))]`.
- The GUI and `tabular mcp` may run concurrently against the same `connections.db` (WAL).
