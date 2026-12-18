# Wave 3B: Project Migrations (numbered up/down, status per connection)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each project gets a migrations folder of numbered `up`/`down` SQL files. Tabular shows, per connection, which migrations are applied, applies the pending ones, rolls back the last ones, and creates a new migration from a Schema Compare result.

**Architecture:** A new headless module `src/migrations/` holds:
- `files.rs`: reads and writes the folder;
- `history.rs`: the per-database history table SQL;
- `status.rs`: a pure merge of files with applied rows;
- `run.rs`: applies through `schema_compare::apply` (Wave 3A), so every statement goes through `connection_safety::assess`.

The folder is `<query root>/<project.query_folder>/Migrations/`, following the `history_harness::file::harness_root` pattern. Files use golang-migrate/dbmate naming (`000001_create_orders.up.sql` + `.down.sql`), so existing repositories work. The applied state lives **in the target database** (table `tabular_schema_migrations`), so a team sees the same status everywhere. The UI is a **Migrations** tab (`window_egui/migrations_ui.rs`), plus a `tabular migrate` CLI for CI.

**Tech Stack:** Rust 2024, egui 0.36, sqlx 0.9, `sha2` 0.11 (checksums; already a dependency), Wave 3A `schema_compare`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 4 ("Migrasi: folder migrasi per project (bernomor, up/down), status terpasang per koneksi, dibuat dari schema compare"). Depends on `docs/superpowers/plans/2026-12-18-wave-3a-schema-compare.md` (Tasks 4-6: `MigrationScript`, `ScriptPair`, `apply::{preflight, apply_statements, transactional_ddl}`).

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings and docs are in English. Icons are `ICON_*`. Use design tokens from `style::tokens`.
- Headless code (`src/migrations/`, `src/migrate_cli.rs`) never imports `window_egui` and never takes `&mut Tabular`.
- Every statement sent to a database (including the history table DDL/DML) passes `connection_safety::assess` through `schema_compare::apply::preflight`. Read-only connections can show status but never apply. A Production environment always needs `style::type_to_confirm` with the database name.
- Statement splitting uses `schema_objects::exec::split_for_engine` (MsSQL `GO`; MySQL `DELIMITER` blocks are not supported in migration files and are rejected with a clear error); identifier quoting uses `schema_objects::sql::quote_ident`.
- File writes are atomic: write a temp file in the same folder, then rename. A new migration never overwrites an existing file. A failed write shows `toasts.error` and is never reported as success.
- No DB call from render paths (`spawn_then`). No new `block_on` (`tests/no_block_on_in_ui.rs`).
- Every new feature gets a menu entry in `app_menu.rs` `MENUS` (a Project menu item), handled in `run_extra_command`.
- clippy `-D warnings`, rustfmt per file, `cargo test` green.

## Current state (verified on `wave-0`)

- No migration runner exists.
- `git::review::sql_in_diff::is_migration_path` (sql_in_diff.rs:348) recognises common migration folders. Reuse it in Task 1 to suggest an existing repo folder.
- `Project` is at project.rs:112 (`query_folder: String`). The query root is `directory::get_query_dir()` (directory.rs:136); `project::ensure_query_folder` is at project.rs:588. The pattern to copy is `history_harness::file::harness_root(query_root, project_query_folder)` (history_harness/file.rs:528). The current project is `window_egui::project_ui::current_project(t)` (project_ui.rs:174).
- Linked connections: `Project.linked_connections`, environments in `ProjectEnv.connections` (project.rs:68). Production detection: `connection_safety::effective(explicit, env)` (:74).
- CLI pattern: `src/data_check_cli.rs` (`pub fn run(rest: &[String]) -> Result<(), String>` :34), dispatched from `agent::cli::try_run_from_args` (src/agent/cli.rs:55; `Some("check") => { init_headless_data_dir(); Some(crate::data_check_cli::run(&args[1..])) }` :65-68).

## Review Focus

1. **An applied file was edited afterwards.** Its checksum no longer matches the history row. Status shows "Changed after apply" for that migration, and "Apply pending" refuses to run until the user picks "Accept new checksum" (an explicit action). Test: `status_flags_checksum_mismatch` (Task 3), `apply_refuses_with_mismatch` (Task 4).
2. **Migration fails halfway on MySQL** (non-transactional DDL). The history row is **not** written. The error names the file and the statement number. The status shows the migration as "Failed (partially applied)" from a `dirty` flag in the history table, so the next run refuses until the user resolves it. Test: `mysql_style_failure_marks_dirty` (Task 4, simulated with SQLite and `transactional = false`).
3. **Two migrations with the same version number**, for example from two branches. Listing reports a validation error naming both files, and nothing applies. Test: `duplicate_versions_are_rejected` (Task 1).
4. **Applied in the database but the file is missing**, for example on another branch. The status shows "Missing file" and rollback past it is refused. Test: `status_reports_missing_file` (Task 3).
5. **The history table does not exist yet** on a Read-only connection. Status shows every file as pending, with the note "No migration history table". No `CREATE TABLE` is attempted. Test: `status_without_history_table_on_read_only` (Task 4).

---

### Task 1: Migration folder model

**Files:**
- Create: `src/migrations/mod.rs` (`pub mod migrations;` in `src/lib.rs`), `src/migrations/files.rs`
- Test: inline (`tempfile`-style dir under `std::env::temp_dir()`; follow the fixture style in `history_harness/file.rs` tests)

**Interfaces:**
- Produces:
  ```rust
  pub const MIGRATIONS_DIR: &str = "Migrations";
  pub fn migrations_root(query_root: &Path, project_query_folder: Option<&str>) -> PathBuf; // like harness_root
  #[derive(Clone, Debug, PartialEq)]
  pub struct MigrationFile { pub version: u64, pub name: String, pub up: PathBuf, pub down: Option<PathBuf>, pub checksum: String /* sha256 hex of up file bytes */ }
  #[derive(Debug, thiserror::Error)]
  pub enum MigrationError { #[error("Duplicate migration version {0}: {1} and {2}")] Duplicate(u64, String, String),
      #[error("{0} has a down file but no up file")] MissingUp(String), #[error("{0}")] Io(String), #[error("{0}")] Invalid(String) }
  pub fn list(dir: &Path) -> Result<Vec<MigrationFile>, MigrationError>; // sorted by version; missing dir → Ok(empty)
  pub fn slugify(name: &str) -> String; // lowercase ascii, [a-z0-9_], max 60
  pub fn next_version(files: &[MigrationFile]) -> u64; // max + 1, min 1
  pub fn write_new(dir: &Path, name: &str, up_sql: &str, down_sql: &str) -> Result<MigrationFile, MigrationError>; // creates dir, refuses existing, atomic
  ```
- Accepted names:
  - `^(\d+)_([A-Za-z0-9_\-]+)\.(up|down)\.sql$`;
  - also a single `^(\d+)_(...)\.sql$`, which is treated as up-only, with `down = None`.

  Other files are ignored. The version is written zero-padded to 6 digits.

- [ ] **Step 1: Write failing tests:**
  - `lists_pairs_sorted_by_version`;
  - `single_sql_file_is_up_only`;
  - `duplicate_versions_are_rejected`: `000002_a.up.sql` and `2_b.up.sql` → `Duplicate(2, ..)`;
  - `down_without_up_is_an_error`;
  - `write_new_refuses_existing_and_pads_version`: writing `"Add Orders!"` at version 3 creates `000003_add_orders.up.sql` and `.down.sql`, and writing the same version again → `Err`;
  - `checksum_changes_with_content`.
- [ ] **Step 2:** `cargo test --lib migrations::files` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(migrations): project migration folder model`.

### Task 2: History table SQL per engine

**Files:**
- Create: `src/migrations/history.rs`
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  pub const HISTORY_TABLE: &str = "tabular_schema_migrations";
  pub struct AppliedRow { pub version: u64, pub name: String, pub checksum: String, pub applied_at: String, pub dirty: bool }
  pub fn create_table_sql(db: &DatabaseType) -> String; // version BIGINT PK, name, checksum, applied_at (server now), dirty boolean/bit/tinyint
  pub fn exists_sql(db: &DatabaseType, database: Option<&str>) -> String; // information_schema / sqlite_master / sys.tables
  pub fn select_sql(db: &DatabaseType) -> String;
  pub fn insert_sql(db: &DatabaseType, row: &AppliedRow) -> String; // literals via schema_objects::sql::sql_literal
  pub fn mark_clean_sql(db: &DatabaseType, version: u64) -> String;
  pub fn delete_sql(db: &DatabaseType, version: u64) -> String;
  pub fn update_checksum_sql(db: &DatabaseType, version: u64, checksum: &str) -> String;
  pub fn parse_rows(set: &schema_objects::exec::ResultSet) -> Result<Vec<AppliedRow>, String>;
  ```
- Rules: MsSQL uses `BIT` for the flag, MySQL `TINYINT(1)`, PG `BOOLEAN`, SQLite `INTEGER`. The timestamp default is `CURRENT_TIMESTAMP`, except MsSQL `SYSUTCDATETIME()`.

- [ ] **Step 1: Write failing tests:**
  - `create_table_per_dialect`: MsSQL contains `[tabular_schema_migrations]` and `BIT`; MySQL uses backticks.
  - `insert_escapes_name`: the name `o'neil` becomes `'o''neil'`.
  - `parse_rows_reads_dirty_flag_variants`: `"1"`, `"true"` and `"t"` → true.
  - `history_round_trip_on_sqlite` (tokio, in-memory): create → insert → select → parse.
- [ ] **Step 2:** `cargo test --lib migrations::history` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(migrations): history table per engine`.

### Task 3: Status merge (pure)

**Files:**
- Create: `src/migrations/status.rs`
- Test: inline

**Interfaces:**
- Consumes: Task 1 `MigrationFile`, Task 2 `AppliedRow`.
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub enum MigrationState { Pending, Applied { at: String }, Dirty, ChecksumMismatch { at: String }, MissingFile { at: String } }
  pub struct MigrationStatus { pub version: u64, pub name: String, pub state: MigrationState, pub has_down: bool, pub note: Option<String> }
  pub struct StatusReport { pub rows: Vec<MigrationStatus>, pub history_table: bool, pub blocking: Option<String> }
  pub fn merge(files: &[MigrationFile], applied: Option<&[AppliedRow]> /* None = no table */) -> StatusReport;
  pub fn pending_up_to(report: &StatusReport, target: Option<u64>) -> Vec<u64>;
  pub fn rollback_candidates(report: &StatusReport, steps: usize) -> Result<Vec<u64>, String>; // newest applied first; Err when one has no down file or is MissingFile
  ```
- `blocking` is set (in English) when any row is `Dirty` or `ChecksumMismatch`. Applying is disabled while it is set.
- Out-of-order pending: a file with a version lower than the highest applied version is listed as `Pending` and is applied in version order. Its `note` is `Some("Older than the last applied migration")`.

- [ ] **Step 1: Write failing tests:**
  - `status_marks_applied_and_pending`;
  - `status_flags_checksum_mismatch` (with `blocking` set);
  - `status_reports_missing_file`;
  - `dirty_row_blocks`;
  - `no_table_means_all_pending`;
  - `rollback_refuses_without_down_file`;
  - `out_of_order_pending_gets_note`.
- [ ] **Step 2:** `cargo test --lib migrations::status` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(migrations): status per connection`.

### Task 4: Runner (up, down, accept checksum)

**Files:**
- Create: `src/migrations/run.rs`
- Test: inline (SQLite in-memory through `catalog::Endpoint`)

**Interfaces:**
- Consumes:
  - Tasks 1-3;
  - Wave 3A `schema_compare::apply::{preflight, transactional_ddl, Preflight}`;
  - `Endpoint::{query, execute, execute_atomic}`;
  - `schema_objects::exec::split_for_engine`.
- Produces:
  ```rust
  pub async fn load_status(ep: &Endpoint, dir: &Path) -> Result<StatusReport, String>; // read-only: exists_sql → select_sql; never creates the table
  pub struct RunPlan { pub versions: Vec<u64>, pub direction: Direction, pub statements: usize, pub preflight: Preflight }
  pub enum Direction { Up, Down }
  pub async fn plan_up(ep: &Endpoint, dir: &Path, target: Option<u64>, mode: SafetyMode) -> Result<RunPlan, String>;
  pub async fn plan_down(ep: &Endpoint, dir: &Path, steps: usize, mode: SafetyMode) -> Result<RunPlan, String>;
  pub struct RunReport { pub done: Vec<u64>, pub failed: Option<(u64, usize /*statement index*/, String /*error*/)> }
  pub async fn execute(ep: &Endpoint, dir: &Path, plan: &RunPlan, mode: SafetyMode, confirmed: bool, cancel: &AtomicBool) -> Result<RunReport, String>;
  pub async fn accept_checksum(ep: &Endpoint, dir: &Path, version: u64, mode: SafetyMode) -> Result<(), String>;
  pub async fn mark_resolved(ep: &Endpoint, version: u64, applied: bool, mode: SafetyMode) -> Result<(), String>; // clears dirty: keeps the row (applied) or deletes it
  ```
- Rules:
  - `plan_*` reloads the status and refuses when `blocking` is set. `preflight` covers every statement in the selected files plus the history DDL/DML.
  - `execute`:
    1. Re-check `preflight` and refuse on `blocked`, or on confirmations without `confirmed`.
    2. Create the history table when it is missing (only for Up).
    3. For each migration:
       - transactional engines: file statements + history insert/delete in one `execute_atomic`;
       - other engines: insert the row with `dirty = true` first, run the statements one by one, then `mark_clean_sql`. On error, leave the row dirty.
  - Cancellation is checked between migrations only, never inside one.
  - Files containing `DELIMITER` → `Err("DELIMITER is not supported in migration files; split the routine into its own statement")`.

- [ ] **Step 1: Write failing tests** (SQLite, temp folder):
  - `apply_pending_then_status_applied`;
  - `apply_up_to_target_version`;
  - `rollback_last_runs_down_and_deletes_row`;
  - `apply_refuses_with_mismatch`;
  - `mysql_style_failure_marks_dirty`: call an internal `execute_with(.., transactional: false)` seam with a failing second statement → the row is dirty, and the next `plan_up` → `Err` containing "Failed (partially applied)";
  - `status_without_history_table_on_read_only`: `load_status` creates nothing, and `plan_up` with `SafetyMode::ReadOnly` → `preflight.blocked.is_some()`;
  - `delimiter_is_rejected`.
- [ ] **Step 2:** `cargo test --lib migrations::run` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(migrations): apply and roll back with history`.

### Task 5: Create a migration from Schema Compare

**Files:**
- Modify: `src/window_egui/schema_compare_ui.rs` (Wave 3A Task 7: add a "Save as Migration…" button next to "Save Script…", enabled when a project is active and the result is non-empty)
- Create: `src/migrations/from_compare.rs`
- Test: inline

**Interfaces:**
- Consumes: `schema_compare::script::{ScriptPair, MigrationScript::render}`, Task 1 `write_new`.
- Produces: `pub fn migration_texts(pair: &ScriptPair, db: &DatabaseType, title: &str) -> (String /*up*/, String /*down*/);`. Each text starts with a header comment (`-- Generated by Tabular Schema Compare`, the source and target labels without credentials, then `warnings` and `manual` lines as `--` comments) followed by the rendered statements. MySQL text never contains `DELIMITER`. Routines that need it are emitted as `manual` lines instead.
- UI: a small modal asks for the name (default `"schema_compare"`), shows the target folder path, and calls `write_new(migrations_root(..), ..)` in `spawn_then` (file I/O stays off the render thread). On success, a toast with "Open Migrations" opens the Task 6 tab.

- [ ] **Step 1: Write failing tests:**
  - `texts_carry_warnings_as_comments`;
  - `mysql_text_has_no_delimiter`;
  - `header_has_no_credentials`: build labels from a `ConnectionConfig` with password `"s3cret"` and assert that the output does not contain it.
- [ ] **Step 2:** `cargo test --lib migrations::from_compare` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(migrations): save a schema compare result as a migration`.

### Task 6: Migrations tab

**Files:**
- Create: `src/window_egui/migrations_ui.rs` (register in `window_egui/mod.rs`)
- Modify:
  - `src/models/structs.rs`: `QueryTab.migrations_state: Option<MigrationsTabState>`, default `None`.
  - `src/window_egui/app_impl.rs`: dispatch.
  - `src/session_restore.rs`: descriptor `"migrations"` holding the project id and connection id.
  - `src/window_egui/split_view.rs`: pane capable.
  - `src/window_egui/app_menu.rs`: Project menu `Item("Migrations", "Project: Migrations", None)`, palette text "Show and apply the project's numbered SQL migrations".
  - `src/window_egui/project_home_ui.rs`: one card line, "N pending migrations on <connection>", loaded in the existing background loader.
- Test: inline pure helpers, plus `NEW_COMMANDS` in app_menu.rs.

**Interfaces:**
- Consumes: Tasks 1-5.
- Produces:
  ```rust
  pub struct MigrationsTabState { pub project_id: String, pub connection_id: Option<i64>, pub database: Option<String>,
      pub report: Option<StatusReport>, pub loading: bool, pub running: bool, pub last_run: Option<RunReport>, pub error: Option<String> }
  pub(crate) fn open_migrations_tab(t: &mut Tabular);
  pub(crate) fn refresh(t: &mut Tabular, tab_id: usize);
  fn state_badge(state: &MigrationState) -> (&'static str, style::Tone); // pure, tested
  ```
- Layout:
  - **Header:** a connection picker that lists the project's linked connections, plus the database.
  - **Header buttons:**
    - Refresh;
    - New Migration… (empty up/down pair, then opened in the File Viewer);
    - Open Folder;
    - Apply Pending;
    - Roll Back Last.
  - **Table:** version, name, state badge, applied at, and actions (Open up / Open down, "Apply up to here").
  - **Blocking banner:** shown when `blocking` is set, with "Accept new checksum" / "Mark resolved" buttons behind `style::confirm_dialog`.
- Apply flow: `plan_up` → preflight → confirm dialog listing the versions and the statement count, plus `type_to_confirm` on Production → `execute`. Everything runs in `spawn_then`, and results are applied by tab id.

- [ ] **Step 1: Write failing tests:** `state_badge_tones` (Pending→Info, Applied→Success, Dirty/Mismatch→Danger, MissingFile→Warning) and `"Project: Migrations"` in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib migrations_ui app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui` → PASS.
- [ ] **Step 5:** Manual check on a SQLite connection in a project:
  1. New Migration, then Apply Pending → Applied.
  2. Roll Back Last → Pending.
  3. Edit the applied file → "Changed after apply" banner.
- [ ] **Step 6:** Commit `feat(migrations): Migrations tab`.

### Task 7: `tabular migrate` CLI

**Files:**
- Create: `src/migrate_cli.rs` (pattern: `src/data_check_cli.rs`; `pub mod migrate_cli;` in `src/lib.rs` next to `data_check_cli` :35)
- Modify: `src/agent/cli.rs` (`Some("migrate")` arm next to `Some("check")` :65, also calling `init_headless_data_dir()`; add it to the usage text)
- Test: inline argument parsing tests

**Interfaces:**
- Produces:
  - `pub fn run(rest: &[String]) -> Result<(), String>` (same shape as `data_check_cli::run`). A failure is an `Err` (exit code 1 via `lib.rs:290`), as `data_check_cli` returns `Err("a Critical data check failed")` at :278.
  - Subcommands: `tabular migrate status|up|down [--project <name|id>] --connection <name|id> [--database <db>] [--to <version>] [--steps <n>] [--yes]`.
  - Behaviour: uses saved connections and the Safety mode, same as `agent::query_cli`. Confirm verdicts need `--yes`. Read-only and Block verdicts → `Err` naming the verdict reason. Status output is a table (via `data_transfer::formats`) or `--json`.
  - `status --check` returns `Err("N pending migrations")` when anything is pending, for CI gates.
  - Gated `#[cfg(not(target_os = "ios"))]`.

- [ ] **Step 1: Write failing tests:** `parses_up_with_target`, `down_requires_steps_default_one`, `unknown_subcommand_is_error`.
- [ ] **Step 2:** `cargo test --lib migrate_cli` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(migrations): tabular migrate CLI`.

### Task 8: ADR and docs

**Files:**
- Create: `docs/adr/0016-project-migrations.md`. Decision: folder layout and golang-migrate naming; history table in the target DB, with name and columns; dirty flag for non-transactional engines; safety rules; why not Flyway naming (follow-up importer).
- Modify: `docs/PROJECTS.md` (section "Migrations"), `docs/USER_GUIDE.md`, `docs/WHATS_NEW.md`, `docs/PLATFORM_INTEGRATION.md` (CLI), `AGENTS.md` layout row (`src/migrations/`, `src/migrate_cli.rs`, `window_egui/migrations_ui.rs`).

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(migrations): ADR 0016 and user docs`.

---

## Self-review notes

- Spec coverage:
  - per-project folder → Task 1;
  - numbered up/down → Task 1;
  - status per connection → Tasks 2-4 and 6;
  - created from schema compare → Task 5.
  - The CLI is an addition that serves CI (`docs/PLATFORM_INTEGRATION.md`). It can be dropped without breaking the rest.
- Open (listed in the report): history table in the target DB vs. local only; Flyway/Liquibase/Prisma folder import.
