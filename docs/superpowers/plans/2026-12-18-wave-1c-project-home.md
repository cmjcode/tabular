# Wave 1C: Project Home and the Cross-Tool Trail

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give each project one overview page, and let the user jump between tools from any table or endpoint.
- A **Project Home** tab for the active project shows its connections, repositories with their current branch, test suites with their last run, the last security audit verdict, the failing data checks, the endpoints no suite tests, and the recent activity across those tools. Every row opens the tool it came from.
- A **trail** starts from a table (sidebar context menu) or an endpoint (HTTP sidebar context menu). From a table it shows the endpoints that use it, the tests that call those endpoints or query the table, and the code files that mention it. From an endpoint it shows its tables, its tests and its route source.

**Architecture:** The data work is headless and unit-tested:
- `src/project_home.rs` turns already-loaded suites, runs, audit and data-check results into a `ProjectHome` summary. A separate blocking loader reads them from disk.
- `src/agent/trail.rs` holds `HeadlessSession::table_trail` and the pure `endpoint_trail`. The endpoint join is lifted out of `agent/context.rs::api_section`, so the AI chat context and the trail share one implementation instead of two copies.

The UI is two thin modules: `src/window_egui/project_home_ui.rs` (a tab kind, the same template as `security_audit_state`) and `src/window_egui/trail_ui.rs` (a floating window). Both load data through `Tabular::spawn_then_once`, and both open other tools through openers that already exist. Entry points go through command keys (`editor::execute_command`), so the menu, the palette, the activity bar and the status bar share one dispatch.

**Tech Stack:** Rust 2024, eframe/egui, `egui_icons`, tokio (`crate::runtime`).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.1 item 8 (Project Home) and item 9 (Jejak lintas alat). Item 1 named a "Project" entry for the activity bar, which Wave 1B did not add; Task 3 adds it here, pointing at Project Home.

**Base:** Wave 1B (`roadmap/wave-1b`) merged into local `main`. This plan uses `activity_bar.rs`, `status_bar.rs` and `app_menu::command_keys` from it.

## Global Constraints

- Comments and doc comments are in Bahasa Indonesia. UI strings are in English (`tests/ui_english_strings.rs`).
- Icons come from `egui_icons::icons::ICON_*`. No emoji, and nothing from `MISSING_GLYPHS` (`tests/ui_glyph_coverage.rs`). The names this plan uses were checked in `egui_icons-0.0.1/src/icons.rs`: `ICON_HOME_OUTLINE`, `ICON_HISTORY`, `ICON_TIMELINE_CLOCK`, `ICON_CODE_BRACES`, `ICON_FILE_CODE`, `ICON_API`, `ICON_TABLE`, `ICON_DATABASE`, `ICON_SOURCE_BRANCH`, `ICON_TEST_TUBE`, `ICON_SHIELD_CHECK`, `ICON_HEART_PULSE`, `ICON_ALERT_CIRCLE`, `ICON_CHECK_CIRCLE`, `ICON_REFRESH`, `ICON_LINK_VARIANT`, `ICON_OPEN_IN_NEW`. New menu items added next to existing emoji items in `schema_menus.rs` still use `ICON_*`.
- No disk, network, git or DB work on a render path. Project Home and the trail load in `Tabular::spawn_then_once` (`src/window_egui/ui_tasks.rs`), and blocking file reads run inside `tokio::task::spawn_blocking`. The render path only reads `Tabular` fields. Git status comes from `git_jobs::refresh_status_of`, which is already a background job.
- Every new user-facing action has a menu bar entry in `src/window_egui/app_menu.rs` and a `PALETTE_COMMANDS` row. The test `new_palette_commands_are_handled_by_the_extra_executor` enforces this.
- Headless code (`project_home.rs`, `agent/trail.rs`) takes plain data, never `&mut Tabular`, and never depends on `window_egui`. Nothing in the trail or the summary carries a `ConnectionConfig`, a secret, a row value or a response body.
- No tool action reports success when it failed. A missing project, suite, request or file shows `toasts.error` or `toasts.info` and opens nothing. The summary is read-only, so it has no saves of its own.
- Gates: `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all --check` are clean. Format each touched file with `rustfmt --edition 2024 <file>`, not `cargo fmt -- <file>`. `cargo test` passes. `tests/no_block_on_in_ui.rs` must not gain a `block_on`.

## Review Focus

1. **Project Home never does I/O while drawing.** Opening the tab starts one job keyed `project_home:<project id>`. The result is stored per project id, never per tab index, so closing or reordering tabs cannot misplace it. Test: `home_result_lands_by_project_id` (Task 2).
2. **"Endpoints without tests" counts the whole project.** An endpoint counts as tested when any enabled step of any suite of the project calls it. Matching uses `http_test_report::endpoint_key`, the key per-suite coverage already uses, so the numbers agree with the suite report. Test: `untested_endpoints_union_all_suites` (Task 1).
3. **No project, no fallback.** Without an active project, "Project: Home" shows one error toast and opens no tab. It never shows the summary of "All projects". Test: `home_needs_an_active_project` (Task 2).
4. **The trail reads only what is already linked.** Code search goes through the same roots as the chat context (`collect_roots`: diagram group repositories, API folder repositories, repo setups). It never runs git and never reads another folder. Snippets pass `repo_scan::redact`. Test: `table_trail_without_diagram_returns_hint_not_error` (Task 4).
5. **The endpoint trail matches by request id first, then by `METHOD /path`.** A request renamed in the collection keeps its links. Test: `endpoint_trail_prefers_request_id` (Task 4).
6. **The chat context does not change.** Lifting the endpoint join out of `api_section` must leave its Markdown output byte-identical. The existing `agent::context` tests stay green, and `api_section_text_unchanged_after_extraction` (Task 4) pins one case.
7. **Session restore skips a removed project and names it,** the same as the other kinds. Test: extend `restore_skips_missing_targets_and_names_them` (Task 3).

---

### Task 1: Headless project summary

**Files:**
- Create: `src/project_home.rs`
- Modify: `src/lib.rs` (`pub mod project_home;` after `pub mod project;`)

**Interfaces:**
- Consumes (all exist; signatures checked):
  - `http_tests::load_project_suites(&str) -> Vec<HttpTestSuite>`, `http_tests::load_runs(&str, usize) -> Vec<TestRun>` (newest first)
  - `http_test_report::compute(&TestRun) -> RunStats`, `RunStats::verdict() -> Verdict`, `Verdict::label()`, `OutcomeCounts::pass_rate()`, `http_test_report::endpoint_key(&SavedRequest) -> String`
  - `security_audit::store::{audit_dir, load_runs_in, load_settings_in}`, `AuditRun::{verdict(&AuditSettings), open_findings(&AuditSettings), worst(&AuditSettings)}`, `Severity::label()`
  - `data_checks::{load_set, load_runs}`, `CheckRun::{verdict, count}`, `CheckStatus::{Failing, Error}`
- Produces:
  ```rust
  /// Data mentah yang sudah dimuat; `summarize` murni terhadap ini.
  pub struct HomeInputs {
      pub suites: Vec<(HttpTestSuite, Option<TestRun>)>, // run terakhir per suite
      pub audit: Option<(AuditRun, AuditSettings)>,
      pub checks_defined: usize,                        // jumlah check di DataCheckSet
      pub checks: Option<CheckRun>,
      pub catalog: Vec<SavedRequest>,                   // request workspace HTTP project
  }
  pub struct RunRow { pub verdict: &'static str, pub pass_rate: f64, pub finished_at: String }
  pub struct SuiteRow { pub id: String, pub name: String, pub steps: usize, pub last: Option<RunRow> }
  pub struct AuditRow { pub verdict: &'static str, pub open: usize, pub worst: Option<&'static str>, pub finished_at: String }
  pub struct ChecksRow { pub verdict: &'static str, pub failing: Vec<String>, pub finished_at: String }
  pub enum ActivityTarget { Suite(String), SecurityAudit, DataHealth }
  pub struct ActivityRow { pub at: String, pub title: String, pub detail: String, pub target: ActivityTarget }
  #[derive(Default)]
  pub struct ProjectHome {
      pub suites: Vec<SuiteRow>,
      pub audit: Option<AuditRow>,
      pub checks_defined: usize,
      pub checks: Option<ChecksRow>,
      pub catalog_size: usize,
      pub untested: Vec<String>,        // "METHOD /path", sorted
      pub activity: Vec<ActivityRow>,   // newest first, max ACTIVITY_CAP
  }
  pub const ACTIVITY_CAP: usize = 10;
  pub fn untested_endpoints(suites: &[HttpTestSuite], catalog: &[SavedRequest]) -> Vec<String>;
  pub fn recent_activity(inputs: &HomeInputs) -> Vec<ActivityRow>;
  pub fn summarize(inputs: &HomeInputs) -> ProjectHome;
  /// Blocking: membaca file suite, run, audit, data check. Panggil dari spawn_blocking.
  pub fn load_inputs(project_id: &str, catalog: Vec<SavedRequest>) -> HomeInputs;
  ```
- Rules:
  - `untested_endpoints` deduplicates the catalog by `endpoint_key` and counts a key as tested when any `enabled` step whose `kind` is HTTP has the same `endpoint_key(&step.request)`.
  - `recent_activity` merges the last run of each suite ("Test run: <suite>", detail = verdict and pass rate), the audit run ("Security audit", detail = verdict and open count), and the data-check run ("Data health", detail = verdict and failing count). It sorts by `chrono::DateTime::parse_from_rfc3339(finished_at)`, newest first. An unparsable time sorts last; it is not dropped.
  - `ChecksRow::failing` lists the `name` of each result whose status is `Failing` or `Error`, Critical first.
  - `load_inputs` uses `load_runs(&suite.id, 1)`, `store::load_runs_in(&store::audit_dir(), id, 1)` with `load_settings_in(&store::audit_dir(), id)`, and `data_checks::load_runs(id, 1)`. Corrupt files are already handled inside those loaders.

- [ ] **Step 1: Write failing tests** (inline `#[cfg(test)]`, built from `HttpTestSuite`/`SavedRequest`/`TestRun` literals):
  - `untested_endpoints_union_all_suites`: the catalog has `GET /a`, `POST /a` and `GET /b`. Suite 1 tests `GET /a`; suite 2 tests `POST /a`, plus a disabled step for `GET /b`. Result is `["GET /b"]`.
  - `untested_endpoints_ignore_base_url_variable`: a step URL `{{base_url_shop}}/a` matches catalog route `/a`.
  - `recent_activity_newest_first_and_capped`: 12 suites with distinct `finished_at` values give 10 rows, newest first. A run with `finished_at = "garbage"` sorts last.
  - `summarize_reports_failing_checks_and_audit_verdict`: one Failing Critical check and one Healthy check give `failing == ["<critical name>"]`. An audit with one open High finding gives verdict `"At risk"` and `open == 1`.
  - `summarize_without_runs_is_empty_not_error`: `HomeInputs` with only suites gives each `SuiteRow.last == None`, `audit == None` and `checks == None`.
- [ ] **Step 2:** Run `cargo test --lib project_home`. Expected: FAIL (the module does not exist).
- [ ] **Step 3:** Implement `src/project_home.rs` and register the module.
- [ ] **Step 4:** Run `cargo test --lib project_home`. Expected: PASS. Run `rustfmt --edition 2024 src/project_home.rs`.
- [ ] **Step 5:** Commit `feat(project): headless Project Home summary`.

### Task 2: Project Home tab

**Files:**
- Create: `src/window_egui/project_home_ui.rs`
- Modify:
  - `src/window_egui/mod.rs`: `mod project_home_ui;`, plus a `Tabular` field `pub project_home: project_home_ui::HomeCache`.
  - `src/window_egui/init.rs`: the field init.
  - `src/models/structs.rs`: `QueryTab::project_home_state: Option<crate::window_egui::project_home_ui::ProjectHomeTabState>` and `None` in the `Default`/constructor near line 3316.
  - The tab-kind touchpoints, each found by grepping `security_audit_state`:
    - `src/editor.rs`: the tab literal ~98, `remember_closed_tab` ~298, the reset ~431 and the reuse check ~840.
    - `src/sidebar_query.rs`: ~573.
    - `src/session_restore.rs`: `is_plain_query_tab` ~135.
    - `src/ai_assistant.rs`: ~813.
    - `src/window_egui/db_context_bar.rs`: `tab_uses_db_context` ~30.
    - `src/window_egui/app_impl.rs`: the render chain ~3379. Add a "Tab Project Home" block after Security Audit, and set `rendered_compare = true` in it.

**Interfaces:**
- Consumes:
  - `project_ui::{ensure_loaded, active}`, `Project::member_connections(&[ConnectionConfig])`, `Project::environment_marks`, `Project::default_diagram_target`
  - `git_jobs::{reload_repos, refresh_status_of}`, `GitUiState::ui(&str) -> Option<&RepoUi>`, `RepoUi.status: Option<RepoStatus>` (`branch`, `ahead`, `behind`), `RepoEntry::in_project`
  - `http_collection::HttpWorkspace::{requests, folders}`, `HttpFolder::all_requests`, `Tabular::yaak_workspaces`
  - Task 1 `project_home::{load_inputs, summarize, ProjectHome}`
  - Openers:
    - `editor::create_new_tab_with_connection_and_database`
    - `Tabular::open_database_diagram(conn_id, db)`
    - `git_graph_jobs::open_graph(t, key)`
    - `integration_test_ui::open_suite(t, id)`
    - `security_audit_ui::open_for_project(t, ctx, id)`
    - `data_health_ui::open_for_active_project(t, ctx)`
    - `integration_test_ui::open_for_active_project(t)`, for "Generate tests" on the untested list
- Produces:
  ```rust
  #[derive(Clone, Debug)]
  pub struct ProjectHomeTabState { pub project_id: String }
  pub enum HomeView { Loading, Ready(Box<project_home::ProjectHome>), Failed(String) }
  #[derive(Default)]
  pub struct HomeCache { pub views: HashMap<String, HomeView> }
  pub fn open_for_active_project(t: &mut Tabular);
  pub fn open_for_project(t: &mut Tabular, project_id: &str) -> bool; // false = project missing
  pub fn reload(t: &mut Tabular, project_id: &str);                     // starts the job
  pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui);
  fn project_catalog(t: &Tabular, p: &Project) -> Vec<SavedRequest>;     // project workspace only; empty without one
  ```
- Behaviour:
  - `open_for_project` reuses an existing tab for that project (`switch_to_tab`). Otherwise it creates one titled `"Home: <project name>"` and calls `reload`.
  - `reload`:
    - sets `views[id] = Loading`;
    - clones the catalog;
    - calls `spawn_then_once(format!("project_home:{id}"), async move { tokio::task::spawn_blocking(move || summarize(&load_inputs(&id, catalog))).await }, |t, r| t.project_home.views.insert(id, Ready/Failed))`. A `JoinError` becomes `Failed(e.to_string())`.
  - On open, when `!t.git.repos_loaded`, it calls `git_jobs::reload_repos`, the same as the Git sidebar and quick open. It then calls `refresh_status_of` for each project repo that has a `path`. The render path only reads `t.git`.
  - Layout: a header with the project name, the active environment and a Refresh button (`ICON_REFRESH`), then cards in a responsive grid. Use 1 column below 720 pt, or `device_profile` metrics if a helper exists (check before use).
    - **Connections**: name, type and environment mark. Click opens a query tab on the connection. A "Diagram" link goes through `default_diagram_target`.
    - **Repositories**: name, branch and ↑ahead/↓behind as text. Click opens the Git graph. A repo without a local path shows "Not cloned".
    - **Test suites**: name, step count and last run verdict with its pass rate. Click opens the suite.
    - **Security audit**: verdict, open findings and worst severity, or "Never run". Click opens the audit.
    - **Data health**: the verdict and the failing check names, or "No checks yet". Click opens Data Health.
    - **Endpoints without tests**: `"{n} of {catalog} endpoints have no test"`, the first 15, and "Generate tests…". Without a project workspace it shows "This project has no HTTP workspace".
    - **Recent activity**: rows from `ProjectHome::activity`. Click opens the target.
  - `Loading` shows a spinner per card. `Failed(msg)` shows the message and Retry.

- [ ] **Step 1: Write failing tests** (inline, `Tabular::new()` fixtures; use `poll_until` as in `ui_tasks.rs`):
  - `home_needs_an_active_project`: no active project. `open_for_active_project` adds no tab, and the toast count goes up by 1 (`t.toasts.history().count()`).
  - `opening_home_twice_reuses_the_tab`: put a project in `t.projects.list` (set `loaded = true`) and set `ui.active_id`. Two calls leave one tab with `project_home_state`.
  - `home_result_lands_by_project_id`: open the tab, close every tab, then poll. `t.project_home.views[id]` is `Ready` or `Failed`, and nothing panics or writes into another tab.
  - `project_catalog_is_scoped_to_the_project_workspace`: two workspaces, and the project points at one. The catalog holds only that workspace's requests, including nested folders.
- [ ] **Step 2:** Run `cargo test --lib project_home_ui`. Expected: FAIL.
- [ ] **Step 3:** Implement the module, the field and every touchpoint listed above.
- [ ] **Step 4:** Run `cargo test --lib project_home_ui`. Expected: PASS. Run `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(project): Project Home tab with connections, repos, tests, audit and data health`.

### Task 3: Entry points and session restore for Project Home

**Files:**
- Modify:
  - `src/window_egui/app_menu.rs`:
    - Project menu: `Item("Project Home", "Project: Home", None)` as the first item, then a `Separator`.
    - `PALETTE_COMMANDS`: `("Project: Home", "Overview of the active project: connections, repositories, tests, audit and data health")`.
    - `run_extra_command` arm: `"Project: Home" => super::project_home_ui::open_for_active_project(t)`.
  - `src/window_egui/activity_bar.rs`: `ActivityItem::Command("Project: Home")`, tooltip "Project Home", `ICON_HOME_OUTLINE`, placed directly after the separator, before Database Diagram.
  - `src/window_egui/status_bar.rs`: the project label becomes a frameless button. Clicking it runs `crate::editor::execute_command(t, "Project: Home")`.
  - `src/session_restore.rs`:
    - `SessionTabKind::ProjectHome { project_id: String }`;
    - a `tab_kind` arm;
    - a `restore_tab` arm: `project_home_ui::open_for_project(t, project_id) && opened_as(t, before, kind)`;
    - add the new kind to `every_special_tab_kind_roundtrips`.

**Interfaces:**
- Consumes: Task 2 `open_for_active_project` and `open_for_project`.
- Produces: the command key `"Project: Home"`.

- [ ] **Step 1: Write failing tests:**
  - In `app_menu.rs`: `project_home_command_is_handled`: `run_extra_command(&mut Tabular::new(), "Project: Home")` returns true. The existing `new_palette_commands_are_handled_by_the_extra_executor` must pass with the new item.
  - In `session_restore.rs`: extend `every_special_tab_kind_roundtrips` with `ProjectHome { project_id: "p-1" }`. Extend `restore_skips_missing_targets_and_names_them` with a `ProjectHome` tab for an unknown project. Its title must be in `skipped`.
  - In `activity_bar.rs`: `activity_items_include_project_home`: some item is `Command("Project: Home")`.
- [ ] **Step 2:** Run `cargo test --lib -- app_menu session_restore activity_bar`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command. Expected: PASS. Run `cargo check`. Expected: clean.
- [ ] **Step 5:** Commit `feat(project): open Project Home from the menu, palette, activity bar and status bar; restore it`.

### Task 4: Headless trail (table → endpoints, tests, code; endpoint → tables, tests)

**Files:**
- Create: `src/agent/trail.rs`
- Modify:
  - `src/agent/mod.rs`: `pub mod trail;`.
  - `src/agent/context.rs`:
    - Lift the join out of `api_section`. `EndpointEntry` becomes `pub(crate) struct TableEndpoint` with the same fields, plus `tests: Vec<TrailTest>` holding suite ids, not only names.
    - Add `pub(crate) fn endpoints_for_tables(state: Option<&DiagramState>, workspaces: &[HttpWorkspace], suites: &[HttpTestSuite], tables: &[String], focus_ids: &HashSet<String>) -> Vec<TableEndpoint>`, sorted as today (path, then `repo_links::method_rank`).
    - `api_section` keeps its signature and renders from `endpoints_for_tables`.
    - Raise `collect_roots`, `scan_root`, `RepoRoot`, `RepoScanOutcome`, `ident_tokens` and `lower_set` to `pub(super)`.

**Interfaces:**
- Consumes: `HeadlessSession::{load_connection, resolve_database, load_any_diagram, app_dir}` (all `pub(super)`, visible inside `agent`), `diagram_notes::resolve_table`, `http_collection::load_workspaces`, `http_tests::load_project_suites`, `repo_setup::store::{RepoSetupStore, FILE_NAME}`, `repo_scan::{redact, Evidence}`, `repo_links::{EndpointTables::from_request, method_rank}`, `http_test_db::DbQueryStep::sql`.
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
  pub struct TrailTest { pub suite_id: String, pub suite_name: String, pub steps: usize }
  #[derive(Debug, Clone, Serialize)]
  pub struct TrailCode { pub root: PathBuf, pub path: String, pub line: usize, pub snippet: String, pub strong: bool }
  #[derive(Debug, Clone, Default, Serialize)]
  pub struct TableTrail {
      pub table: String,
      pub endpoints: Vec<TableEndpoint>,   // from context.rs
      pub db_tests: Vec<TrailTest>,        // suites whose db_query steps read the table
      pub code: Vec<TrailCode>,            // max MAX_TRAIL_CODE = 40
      pub hints: Vec<String>,              // e.g. no diagram, no repository linked
  }
  pub struct TrailRequest { pub connection_id: i64, pub database: Option<String>, pub table: String, pub project_id: Option<String>, pub with_code: bool }
  impl HeadlessSession { pub async fn table_trail(&self, req: &TrailRequest) -> Result<TableTrail, AgentError>; }

  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct TrailTable { pub connection_id: i64, pub database: String, pub table: String }
  #[derive(Debug, Clone, Default)]
  pub struct EndpointTrail { pub tables: Vec<TrailTable>, pub tests: Vec<TrailTest>, pub source: Option<String> }
  /// Murni: diagrams = (conn_id, db, state) dari `repo_links::load_diagram_files` + tab terbuka.
  pub fn endpoint_trail(req: &SavedRequest, diagrams: &[(i64, String, DiagramState)], suites: &[HttpTestSuite]) -> EndpointTrail;
  ```
- Rules:
  - `table_trail` loads workspaces and project suites with `spawn_blocking`, the same way `table_context` does. It resolves `focus_ids` the same way, then calls `endpoints_for_tables`.
  - `db_tests` comes from `ident_tokens(&step.db.sql)` containing the lowercased table name or its short name.
  - With `with_code`, `table_trail` calls `collect_roots` and then `scan_root` once per root. Every `Evidence` becomes a `TrailCode` with `snippet = redact(snippet.trim())`, strong hits first.
  - No diagram, or no repository, is a `hint`, not an `Err`. `Err` is only for an unknown connection or database.
  - `endpoint_trail` first matches `EndpointLink.request_id == req.id`. Otherwise it matches `METHOD` plus `path`, where the path is `EndpointTables::from_request(req).path`. Tables map to node titles through `knowledge::node_name`. Tests match steps by `request_id`, then by `http_test_report::endpoint_key`. `source` is the first `EndpointLink.source`, else `req.source`.

- [ ] **Step 1: Write failing tests:**
  - In `context.rs`: `api_section_text_unchanged_after_extraction`. Record the current `api_section` output for the fixture of the existing test `options_turn_sections_off_and_requests_add_endpoints` as a string constant before refactoring. Assert equality after the refactor.
  - In `trail.rs`:
    - `endpoint_trail_prefers_request_id`: two links. One has `request_id = "r1"` and path `/old`. The request is `id = "r1"` with URL `/new`. The table of the `/old` link is returned.
    - `endpoint_trail_falls_back_to_method_and_path`: the request has no link id, and `GET /users/{id}` matches a link `GET /users/{id}`.
    - `endpoint_trail_lists_tests_by_id_and_key`: one suite step points at the request id, and another suite's step has the same `METHOD /path`. Both suites are listed, each with `steps == 1`.
    - `db_steps_count_as_table_tests`: a `db_query` step `SELECT 1 FROM public.orders WHERE id = {{id}}` gives `db_tests` for table `orders`.
    - `table_trail_without_diagram_returns_hint_not_error`: an in-memory SQLite cache pool and a SQLite connection row, set up as in the `agent::core` tests. `table_trail` returns `Ok`, empty `endpoints` and `code`, and a non-empty `hints`.
- [ ] **Step 2:** Run `cargo test --lib agent::trail agent::context`. Expected: the new trail tests FAIL. Run the pin test before the refactor and confirm it PASSES on the old code.
- [ ] **Step 3:** Do the refactor, then implement `trail.rs`.
- [ ] **Step 4:** Run `cargo test --lib agent::`. Expected: PASS, including all existing context and knowledge tests.
- [ ] **Step 5:** Commit `feat(agent): table and endpoint trail shared with the chat context`.

### Task 5: Trail window and table context menu

**Files:**
- Create: `src/window_egui/trail_ui.rs`
- Modify:
  - `src/window_egui/mod.rs` (`mod trail_ui;` and the field `pub trail: trail_ui::TrailState`) and `init.rs`.
  - `src/window_egui/app_impl.rs`: call `trail_ui::render(self, ctx)` next to `data_health_ui::render(self, ctx)` (~5467).
  - `src/window_egui/schema_actions.rs`: add `SchemaAction::ShowTrail { conn_id: i64, database: Option<String>, table: String, focus: trail_ui::TrailFocus }`. Add its arm in `render_schema_ui` next to `RecommendQueries` (~707). Add it to both exhaustive "return" lists (~758 and ~911).
  - `src/window_egui/schema_menus.rs`: in `table_menu_items`, after "Recommend Queries…", add three items:
    - `"{ICON_API} Show Endpoints Using This Table"` (focus `Endpoints`);
    - `"{ICON_FILE_CODE} Show Code"` (focus `Code`);
    - `"{ICON_TEST_TUBE} Show Tests"` (focus `Tests`).
  - `src/window_egui/app_menu.rs`: Project menu `Item("Table Trail…", "Project: Table Trail", None)`, a `PALETTE_COMMANDS` row `("Project: Table Trail", "Endpoints, tests and code that use the table of the active tab")`, and a `run_extra_command` arm.

**Interfaces:**
- Consumes: Task 4 `HeadlessSession::table_trail`, `TrailRequest`. `Tabular::db_pool: Option<Arc<SqlitePool>>`, `config::get_data_dir()`, and `project_ui::active`. `http_repo::perform(t, RepoAction::OpenRequest { request_id, label })`, `integration_test_ui::open_suite`, `file_viewer_ui::open_path(t, &Path)`, and `Tabular::open_table_focus_diagram(conn_id, db, table)`.
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
  pub enum TrailFocus { #[default] Endpoints, Tests, Code }
  pub enum TrailSubject { Table { conn_id: i64, database: Option<String>, table: String }, Endpoint { request_id: String, label: String } }
  pub enum TrailView { Loading, Table(Box<TableTrail>), Endpoint(Box<EndpointTrail>), Failed(String) }
  #[derive(Default)]
  pub struct TrailState { pub open: bool, pub subject: Option<TrailSubject>, pub focus: TrailFocus, pub view: Option<TrailView>, pub seq: u64 }
  pub fn open_table(t: &mut Tabular, conn_id: i64, database: Option<String>, table: String, focus: TrailFocus);
  pub fn render(t: &mut Tabular, ctx: &egui::Context);
  /// "Table: orders" pada tab browse → Some("orders").
  pub(crate) fn trail_target_from_tab(title: &str, is_table_browse_mode: bool) -> Option<String>;
  ```
- Behaviour:
  - `open_table` bumps `seq` and sets `view = Loading`. It then calls `spawn_then_once(format!("trail:{conn_id}:{db}:{table}"), …)` with a `HeadlessSession::new((*pool).clone()).with_app_dir(get_data_dir())`. The result is applied only when `t.trail.seq` still equals the captured value, so a newer trail is never overwritten by an older one.
  - Without `db_pool`, it shows `toasts.error("The local cache is not ready yet")` and opens nothing.
  - The window is an `egui::Window` titled "Trail: <table>", resizable, with three collapsible sections:
    - **Endpoints**: `METHOD path`, the summary, and the test count, or "no test" in the warning color. Click opens the request when a `request_id` exists. Otherwise it shows `toasts.info` with the same text as the diagram's `OpenEndpointRequest` arm.
    - **Tests**: suite name and step count, from both endpoint tests and `db_tests`. Click opens the suite.
    - **Code**: `path:line` and the snippet in monospace (use `.family(egui::FontFamily::Monospace)`, not `.monospace()`, see the egui `override_font_id` note). Click opens `root.join(path)` in the File Viewer. If the file is gone, show `toasts.error`.
  - The section matching `focus` starts open and is scrolled into view. `hints` show as small text under the title.
  - `"Project: Table Trail"` uses `trail_target_from_tab` with the active tab's `connection_id` and `database_name`. Without a browse tab it shows `toasts.info("Open a table first (double-click it in the sidebar), or right-click a table > Show Endpoints Using This Table")`.

- [ ] **Step 1: Write failing tests:**
  - `trail_target_from_tab_reads_browse_titles`: `("Table: orders", true)` gives `Some("orders")`. `("Table: orders", false)` gives `None`. `("Untitled Query", true)` gives `None`.
  - `stale_trail_result_is_dropped`: call `open_table` twice for different tables, apply the first result last by hand (through the same apply fn with the old `seq`), and assert the view still belongs to the second subject.
  - `table_trail_command_is_handled`: `run_extra_command(&mut Tabular::new(), "Project: Table Trail")` returns true.
- [ ] **Step 2:** Run `cargo test --lib trail_ui table_trail_command`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command. Expected: PASS. Run `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(trail): show endpoints, tests and code for a table`.

### Task 6: Endpoint trail from the HTTP sidebar

**Files:**
- Modify:
  - `src/sidebar_collection.rs`: `RequestAction::ShowTrail` (~959). Add a `"Show Tables and Tests"` item to both context menus (~1353 and ~1372), after "Open Request", and a handler arm next to `RequestAction::Duplicate` (~482).
  - `src/window_egui/trail_ui.rs`: `pub fn open_endpoint(t: &mut Tabular, request_id: String, label: String)`, and an Endpoint layout in `render`.
  - `src/http_repo.rs`: reuse `pub(crate) fn diagrams_dir(app: &Tabular)`, without copying it.

**Interfaces:**
- Consumes: Task 4 `endpoint_trail`, `repo_links::{load_diagram_files, guess_db_name}`, `http_tests::load_project_suites` (or `load_suites` without an active project), and `http_collection::find_request` (`src/http_collection.rs:304`; check its exact parameters before calling it).
- Behaviour:
  - `open_endpoint` copies the `SavedRequest`, the open diagram tabs' `(conn, db, state)`, and the diagrams dir.
  - In `spawn_then_once(format!("trail:req:{id}"), …)`, a `spawn_blocking` loads the diagram files and suites and runs `endpoint_trail`. Open tabs come before files, the same order as `http_repo::build_index`.
  - The window title is "Trail: METHOD /path".
    - **Tables**: `conn · db · table`; click runs `open_table_focus_diagram`.
    - **Tests**: click opens the suite.
    - **Source**: shows the `source` text. When the request's folder has a local repo path (`HttpFolder::local_repo_path`), clicking opens `<repo>/<file>` from `source` (`path:line`) in the File Viewer.
  - A request that no longer exists shows `toasts.error("This request no longer exists")`.

- [ ] **Step 1: Write failing test:**
  - `request_menu_offers_trail`: `RequestAction::ShowTrail` exists, and the handler with an unknown request id adds one error toast and opens no window (`t.trail.open == false`).
- [ ] **Step 2:** Run `cargo test --lib request_menu_offers_trail`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(trail): show tables and tests for an HTTP endpoint`.

### Task 7: Docs, roadmap and full gates

**Files:**
- Create: `docs/PROJECT_HOME.md`, an English user doc. It covers what each card shows and where its data comes from, the two trail entry points, what the trail reads (only linked repositories, redacted snippets), and the limits (no line jump in the File Viewer yet; the code search needs a linked repository).
- Modify:
  - `AGENTS.md`: a Layout row `Project Home and trail | src/project_home.rs, src/agent/trail.rs (headless), src/window_egui/{project_home_ui,trail_ui}.rs | …`.
  - `docs/PROJECTS.md`: a link to the new doc.
  - `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.1 items 8 and 9: mark them done in Wave 1C. In item 1, note that the Project entry was added in Wave 1C.

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** Run the full gates: `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features collab -- -D warnings`, `cargo fmt --all --check` and `cargo test`. Expected: all pass. If `perf_big_document` fails only in the full suite, rerun it alone; it is load-sensitive, not a regression.
- [ ] **Step 3:** Do a visual check, following the example-plus-`ViewportCommand::Screenshot` routine with a scratch `HOME` and `TABULAR_DATA_DIR`. Check that the Project Home cards and the trail window show icons, not tofu boxes.
- [ ] **Step 4:** Commit `docs: Project Home and the cross-tool trail; mark roadmap 3.1 items 8 and 9 done`.
