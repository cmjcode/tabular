# Wave 3D: Large Results, Native Parameters, Environment Variables, Grid Edits in Transactions

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Four changes to query execution:
1. Big result sets show their first rows quickly.
2. Stop keeps the rows already fetched instead of throwing them away.
3. Query parameters (`:name`, `?`, `$1`) are sent as native bind parameters, not spliced text. Project environment `{{var}}` values are checked by Safety mode *after* substitution, and they also work in manual-commit tabs.
4. Grid edits in a manual-commit tab run inside that tab's open transaction.

**Architecture:**
- **Streaming and Stop.** Rows already stream with a cap (`fetch_rows_limited!`, execute.rs:21-42). This plan adds two things:
  - a per-job `StopFlag` checked inside that loop. Stopping ends the fetch and returns the rows so far with `stopped = true`;
  - one early partial message with the first `EARLY_ROWS = 500` rows, so the grid fills while the rest is still being read.
- **Native parameters.** New `query_params::bind` (headless) turns placeholders into each driver's native style. The values travel in `QueryExecutionOptions.params`. The PG, MySQL, SQLite and MsSQL executors bind them; the MsSQL binding copies `agent::bound_query::run_mssql`, bound_query.rs:297-340.
- **Environment variables.** `{{var}}` substitution moves in front of `assess`.
- **Grid edits in a transaction.** They become a new `SessionCommand::ExecuteBatch`, run under a savepoint inside the open transaction.

**Tech Stack:** Rust 2024, sqlx 0.9 (`fetch` streams, `bind`), `mssql-client` 0.20 (`query_multiple` with `&[&dyn ToSql]`), tokio (`crate::runtime`).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3:
- item 5 ("Streaming hasil besar dengan stop dini; parameter sebagai bind native; variabel `{{var}}` per environment di editor");
- item 6 ("Edit grid di dalam transaksi manual-commit").

Gap rows in §2.1: `src/window_egui/pagination.rs`, `src/query_params.rs`, `src/connection/session.rs`, ADR 0001.

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings and docs are in English. Icons come from `ICON_*`. Spacing and colour come from `style::tokens` / `style::Tone`.
- `connection_safety::assess` must see the SQL that will actually run. After this plan that means the text after `{{var}}` substitution, with parameter placeholders left in place.
- Statements are split with `connection::sql::split_sql_segments`. Identifiers are quoted with `schema_objects::sql::quote_ident`.
- MsSQL keeps `MssqlOptions::from_connection` on every connection. Never emit `OFFSET/FETCH` without `driver_mssql::is_legacy_server`.
- No new `block_on` (`tests/no_block_on_in_ui.rs`). Results are applied by tab id.
- A grid save that fails inside the transaction must say so and roll back to its savepoint. It is never reported as saved.
- Query history stores the SQL with placeholders plus the parameter names, never secret environment values.
- Every new user-visible command gets a menu entry plus palette command (`app_menu.rs`). New keymap actions must pass `default_bindings_have_no_conflicts` (keymap.rs:756).
- clippy `-D warnings`, rustfmt per file, `cargo test` green.

## Current state (verified on `wave-0`)

- **Streaming with a cap.**
  - The cap is the setting `max_result_rows` (config.rs:684, default `DEFAULT_MAX_RESULT_ROWS = 50_000` :764). It reaches jobs as `QueryExecutionOptions.max_rows` (execute.rs:580, session.rs:135).
  - The executors are MySQL `run_mysql_statement` (:170), PG `execute_postgres_query_job` (:1695, macro use ~1837) and SQLite `execute_sqlite_query_job` (:2026, ~2142). MsSQL goes through `driver_mssql::execute_query_multi_bounded` (:705 → driver_mssql.rs:1024).
  - The truncation toast is in query_jobs.rs:66.
- **Cancel aborts and loses everything.** The Cancel chip in render_dialogs.rs:1706-1717 calls `cancel_active_query_job(job_id)` (query_jobs.rs:942), which aborts the tokio `JoinHandle` and sends `pg_cancel_backend` / `KILL QUERY` (`cancel_backend_query`, execute.rs:440). No rows reach the grid.
- **One final message per statement.**
  - Results travel over `query_result_sender: mpsc::Sender<QueryResultMessage>` and are drained at app_impl.rs:923.
  - Dispatch is `handle_query_result_message` (query_jobs.rs:4) → `editor::process_query_result` (editor.rs:10833).
- **Parameters are a text splice.**
  - `query_params::scan` (:93) detects `:name`, `$1` and `?`. `substitute` (:275) splices escaped literals.
  - The dialog is `dialog::render_parameter_dialog` (dialog.rs:2688; Execute at :2837 → `editor::execute_query_with_safety`), opened from `execute_query_internal` (editor.rs:10232/10285 → `open_parameter_dialog` :10297).
- **`{{var}}` substitution.**
  - It runs in `prepare_query_job` (execute.rs:518-522) using `project_ui::sql_vars_for_connection` (project_ui.rs:185; non-secret only) and `project::substitute` (project.rs:455).
  - It runs **after** `assess` (editor.rs:10354/10373 sees the raw `{{…}}` text), and the manual-commit path (`execute_statements_in_session`, editor.rs:10715) never substitutes.
- **Grid saves bypass the session.**
  - `request_save_review` (grid_state.rs:805) warns at :846-854 that saves happen outside the transaction.
  - `spreadsheet_save_changes` (spreadsheet.rs:1164) → `execute_spreadsheet_statements` (:643) → `run_grid_save` (query_jobs.rs:580) → `connection::atomic::execute_in_transaction` (atomic.rs:175) on a pool connection.
  - The only safety check is the Read-only one (grid_state.rs:817, spreadsheet.rs:1180).
- **Session.**
  - `SessionCommand { Execute{job_id, sql}, Commit, Rollback, Close }` (session.rs:22), `SessionHandle` (:31), `run_session` (:165), `run_statement` (:553).
  - `TransactionalStatement { sql, expected_rows }` (atomic.rs:14).

## Review Focus

1. **Stop during a long fetch keeps rows and says so.** Stopping a 2-million-row PG query after about 1 s shows the rows read so far. The status reads "Stopped after N rows (more rows were available)". The server query is cancelled, so no CPU is left burning on the server. Test: `stop_flag_returns_partial_rows` (Task 1). The manual check is in Task 2.
2. **A `{{schema}}` variable that resolves to a Production-only target.** Today `assess` sees `DELETE FROM {{t}}` and may misjudge it. After this plan it sees `DELETE FROM orders` (no WHERE), and that triggers the no-WHERE confirmation. Test: `assess_runs_on_substituted_text` (Task 5).
3. **`?` inside a string literal or a PG `jsonb ? 'key'` operator** is not treated as a parameter. Binding never shifts parameter numbers. The scanner already skips both, and `bind` must reuse `scan` ranges rather than re-scan. Test: `bind_ignores_question_mark_operators_and_literals` (Task 3).
4. **The grid save fails inside a manual-commit transaction** (an expected-row mismatch, or a constraint violation). Earlier statements of the same save are rolled back to the savepoint. The user's earlier uncommitted work in the transaction stays intact, and the grid keeps the pending edits. Test: `grid_batch_failure_rolls_back_to_savepoint` (Task 6).
5. **A multi-statement script with parameters.** Native binding is per statement. Each statement gets only its own placeholders, and a name used in two statements is bound in both. Test: `bind_splits_parameters_per_statement` (Task 3).

---

### Task 1: Stop flag inside the streaming fetch

**Files:**
- Modify:
  - `src/connection/types.rs`: `QueryExecutionOptions` (:36) gains `pub stop: StopFlag`; `QueryResultMessage` (:106) and `QueryJobOutput` (:133) gain `pub stopped: bool`.
  - `src/connection/execute.rs`: `fetch_rows_limited!` (:21) gains a `$stop` argument and returns `(rows, truncated, stopped)`. Update every call site (MySQL ~1184, PG ~1837, SQLite ~2142) and session.rs.
  - `src/driver_mssql.rs`: `execute_query_multi_bounded` / `execute_query_bounded` (:1024) take `stop: &StopFlag`.
- Test: inline in execute.rs (`#[cfg(test)]`, SQLite in-memory pools, as the existing tests there do)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default)]
  pub struct StopFlag(Arc<AtomicBool>);
  impl StopFlag { pub fn stop(&self); pub fn is_stopped(&self) -> bool; }
  ```
- In the macro, the flag is checked before every `rows.push`. When it is set: `stopped = true; truncated = true; break`. The sqlx stream is dropped there, and so is the SQLite statement guard, which interrupts SQLite.

- [ ] **Step 1: Write the failing test** `stop_flag_returns_partial_rows` (tokio). Use a SQLite recursive CTE producing 1 000 000 rows and `max_rows = 2_000_000`. A spawned task sets the flag once the first row is seen: poll `timing::first_row` or simply sleep 20 ms. Assert that `rows.len() > 0`, `rows.len() < 1_000_000`, and `stopped && truncated`. Add a second test, `stop_before_start_returns_no_rows`.
- [ ] **Step 2:** `cargo test --lib execute::tests::stop` → FAIL.
- [ ] **Step 3:** Implement and thread `stopped` through to `QueryResultMessage` (execute.rs:849-905).
- [ ] **Step 4:** → PASS. Then run `cargo test --lib connection::` to check the existing execution tests are still green.
- [ ] **Step 5:** Commit `feat(query): stop flag keeps rows already fetched`.

### Task 2: "Stop" keeps rows, "Cancel" discards; early first rows

**Files:**
- Modify:
  - `src/window_egui/render_dialogs.rs`: the running-query chip (:1706-1717) gets two buttons. **Stop** (`ICON_STOP`, hover "Stop fetching and keep the rows already loaded") and **Cancel** (as today).
  - `src/window_egui/query_jobs.rs`:
    - add `stop_query_job(job_id)` next to `cancel_active_query_job` (:942);
    - `jobs.stop_flags: HashMap<u64, StopFlag>` is filled by `spawn_query_job` (execute.rs:600) and pruned with the job;
    - add a `stopped` toast/status next to the truncation toast (:66).
  - `src/connection/execute.rs`:
    - after `EARLY_ROWS` rows, PG/MySQL/SQLite send one `QueryResultMessage { partial: true, .. }` through a cloned sender;
    - add `pub partial: bool` to `QueryResultMessage`.
  - `src/window_egui/query_jobs.rs`: `handle_query_result_message` applies a `partial` message to the tab's grid by tab id without clearing the job. The final message replaces it.
  - `src/keymap.rs`: `Action::StopQuery`, id `"stop_query"`, label "Stop fetching (keep rows)", default `Cmd+Shift+Period` (`Cmd+Period` is already Quick fix, keymap.rs:74). Check `default_bindings_have_no_conflicts` (:756).
  - `app_menu.rs`: a Query menu `Item("Stop Fetching", "Query: Stop Fetching", Some(Action::StopQuery))` that stops the active tab's running jobs.
- Test: inline in query_jobs.rs; `NEW_COMMANDS`

**Interfaces:**
- Consumes: Task 1 `StopFlag`.
- Produces:
  - `pub(crate) const EARLY_ROWS: usize = 500;` (execute.rs).
  - `pub(crate) fn stop_query_job(&mut self, job_id: u64) -> bool`. It sets the flag, then schedules `cancel_queries_on_server(&[job_id])` (query_jobs.rs:778) after 2 s if the job has not finished. This stops server work for statements that are still running and have not produced rows yet.
  - `pub(crate) fn stopped_status(rows: usize) -> String` → `"Stopped after {rows} rows (more rows were available)"`.

- [ ] **Step 1: Write failing tests:**
  - `partial_message_then_final_replaces_rows`: feed `handle_query_result_message` a partial message with 500 rows, then a final one with 800 rows, both for tab id X. The tab shows 800 rows, and the job is removed only after the final message.
  - `stopped_status_text`.
  - `stop_command_is_registered` (`NEW_COMMANDS`).
- [ ] **Step 2:** `cargo test --lib query_jobs app_menu keymap` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Manual check: PG `SELECT g FROM generate_series(1, 5000000) g` with max rows set to 10 000 000.
  - The first rows appear within about 1 s.
  - Stop keeps them and shows the stopped status.
  - `pg_stat_activity` shows no leftover active query after about 3 s.
- [ ] **Step 6:** Commit `feat(query): first rows early; Stop keeps rows`.

### Task 3: `query_params::bind`, the headless native binding

**Files:**
- Modify: `src/query_params.rs`
- Test: inline

**Interfaces:**
- Consumes: `scan` (:93), `Placeholder` (:14), `ParamValue`/`ParamKind` (:59/:23), `connection::sql::split_sql_segments`.
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub enum BindValue { Null, Int(i64), Float(f64), Text(String) }
  #[derive(Clone, Debug, PartialEq)]
  pub struct BoundStatement { pub sql: String, pub params: Vec<BindValue> }
  /// Satu entri per statement (hasil split_sql_segments). Raw → disisipkan sebagai teks (seperti sekarang), sisanya bind native.
  pub fn bind(sql: &str, db: &DatabaseType, values: &[ParamValue]) -> Result<Vec<BoundStatement>, String>;
  pub fn to_bind_value(value: &ParamValue) -> Result<BindValue, String>; // Auto: int → Int, float → Float, "NULL"/empty+Null kind → Null, else Text
  ```
- Native style per engine:
  - PostgreSQL: `$1..$n`, numbered per statement.
  - MySQL and SQLite: `?`.
  - MsSQL: `@P1..@Pn`.

  A named `:x` used twice gives two positional entries with the same value, except on PG, where `$k` is reused.
- `ParamKind::Raw` keeps today's splice. `has_raw` (:293) still drives the dialog's warning.

- [ ] **Step 1: Write failing tests:**
  - `bind_pg_reuses_numbers_for_same_name`: `select :a, :b, :a` → `select $1, $2, $1` with 2 params.
  - `bind_mysql_repeats_values`: the same SQL → `?, ?, ?` with 3 params.
  - `bind_mssql_uses_at_p`.
  - `bind_ignores_question_mark_operators_and_literals`: `select '?' , data ? 'k', :id` on PG → only `:id` is bound, as `$1`.
  - `bind_splits_parameters_per_statement`: `select :a; select :a, :b` → 2 statements, with params `[a]` and `[a, b]`.
  - `raw_kind_is_spliced`.
  - `auto_kind_infers_types`.
- [ ] **Step 2:** `cargo test --lib query_params` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(params): native bind statements`.

### Task 4: Executors bind parameters

**Files:**
- Modify:
  - `src/connection/types.rs`: `QueryExecutionOptions.params: Vec<query_params::BindValue>`, default empty.
  - `src/connection/execute.rs`:
    - when `params` is non-empty, the job holds exactly one statement (Task 4's caller guarantees that);
    - PG and SQLite build `sqlx::query(sql)` with `.bind(...)` per value (`Null` → `Option::<String>::None`);
    - MySQL does the same, and the error-1295 raw fallback (:162) is refused with params ("This statement cannot use parameters on MySQL; use Raw values");
    - MsSQL follows bound_query.rs:318-333.
  - `src/dialog.rs:2837`: replace `query_params::substitute` with `query_params::bind`. Each `BoundStatement` becomes one job, through a new `editor::execute_bound_with_safety(tabular, statements)` that runs `assess` on each `sql` (placeholders in place) and then dispatches like `execute_query_with_safety`.
  - The history entry text is the placeholder SQL plus the comment `-- params: a, b`.
- Test: inline in execute.rs (SQLite), live PG/MySQL in `live_db_tests.rs`

**Interfaces:**
- Consumes: Task 3.
- Produces: `pub(crate) fn execute_bound_with_safety(tabular: &mut Tabular, statements: Vec<query_params::BoundStatement>)` in editor.rs.

- [ ] **Step 1: Write failing tests:**
  - `sqlite_job_binds_params` (`select ? as a, ? as b` with Int 1 and Text `"x'y"` → row `["1", "x'y"]`).
  - `sqlite_null_param_is_null_cell`.
  - Live, gated: `pg_job_binds_params`, `mysql_job_binds_params`.
- [ ] **Step 2:** `cargo test --lib execute::tests::bind` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Manual check: run `select * from users where email = :email` with the value `a' or '1'='1`. It returns 0 rows, and the history shows `:email`, not the value.
- [ ] **Step 6:** Commit `feat(params): run parameters as native binds`.

### Task 5: `{{var}}` substitution before Safety, in every path

**Files:**
- Modify:
  - `src/editor.rs`:
    - add `resolve_env_vars(tabular, connection_id, &str) -> EnvResolved`;
    - call it at the top of `execute_query_with_safety` (:10318) and `execute_query_bypass_checks` (:10385), before `assess_query_for_active_tab` (:10354);
    - `execute_statements_in_session` (:10715) receives already-substituted statements.
  - `src/connection/execute.rs:518-522`: remove the substitution from `prepare_query_job`. It is now done by the caller, and leaving it would double-substitute values that contain `{{`.
  - `src/query_diagnostics/`: a new local lint `SQL-VAR-001` "Unknown variable `{{name}}` in the active environment", with an `explain.rs` entry and a `### SQL-VAR-001` heading in `docs/QUERY_DIAGNOSTICS.md`.
  - `src/window_egui/status_bar.rs`: show the active project environment name, which is clickable and opens the project's environment switcher (reuse the Project menu's environment command).
- Test: inline in editor.rs and query_diagnostics

**Interfaces:**
- Produces:
  ```rust
  pub(crate) struct EnvResolved { pub text: String, pub unknown: Vec<String>, pub used: Vec<String> }
  pub(crate) fn resolve_env_vars(tabular: &Tabular, connection_id: i64, text: &str) -> EnvResolved;
  ```
- Rules:
  - Unknown variables are left in place (today's behaviour) and block execution with a toast: "Unknown variable {{x}} in environment <env>". Sending `{{x}}` to the server is never useful.
  - Secret variables stay unavailable to SQL, as `sql_vars_for_connection` does today. History stores the text **before** substitution.

- [ ] **Step 1: Write failing tests:**
  - `assess_runs_on_substituted_text`: environment `t=orders`; `DELETE FROM {{t}}` in `ConfirmWrites` → the verdict reason mentions `orders`.
  - `unknown_variable_blocks_with_toast`.
  - `session_path_substitutes_vars`: a tx_mode tab; the statements sent to a fake `SessionHandle` channel contain the substituted text.
  - `history_keeps_unsubstituted_text`.
  - `var_lint_flags_unknown_name`.
- [ ] **Step 2:** `cargo test --lib editor::tests::env query_diagnostics` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --lib explain` (docs headings) → PASS.
- [ ] **Step 5:** Commit `fix(env-vars): substitute before Safety mode and in manual-commit tabs`.

### Task 6: Session batch with savepoint

**Files:**
- Modify: `src/connection/session.rs`
  - `SessionCommand::ExecuteBatch { job_id: u64, statements: Vec<atomic::TransactionalStatement> }`;
  - handling in `run_session` (:165).
- Test: inline (SQLite session, the same fixture style as the existing session tests)

**Interfaces:**
- Produces:
  - `SessionCommand::ExecuteBatch`. The result arrives as one `QueryResultMessage` with `affected_rows = Some(total)`, or `error` with the failing statement.
  - `fn savepoint_sql(db: &DatabaseType, name: &str) -> (String /*create*/, String /*rollback to*/, Option<String> /*release*/)`:
    - PG, MySQL, SQLite: `SAVEPOINT x` / `ROLLBACK TO SAVEPOINT x` / `RELEASE SAVEPOINT x`;
    - MsSQL: `SAVE TRANSACTION x` / `ROLLBACK TRANSACTION x` / none.
- Behaviour:
  1. Begin the transaction lazily if none is open (the same as `Execute`), then create savepoint `tabular_grid_<job_id>`.
  2. Run each statement and check `expected_rows`.
  3. On any error or mismatch: roll back to the savepoint and report the error. On success: release. Never commit.

- [ ] **Step 1: Write failing tests:**
  - `grid_batch_runs_inside_open_transaction`: execute `insert a`, then a batch `update`, then `Rollback` → neither change persists.
  - `grid_batch_failure_rolls_back_to_savepoint`: execute `insert a` (uncommitted), then a batch where the second statement's `expected_rows` mismatches. The batch error names it. Then `Commit` → `a` exists and the batch's first update does not.
  - `savepoint_sql_per_dialect`.
- [ ] **Step 2:** `cargo test --lib session` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(session): grid batches run under a savepoint in the open transaction`.

### Task 7: Grid save uses the session in manual-commit tabs (and Safety mode)

**Files:**
- Modify:
  - `src/window_egui/query_jobs.rs`: in `run_grid_save` (:580), when the active tab has `tx_mode && session.is_some()`, send `ExecuteBatch` to that session instead of using a pool. Register the job like `execute_statements_in_session` does (editor.rs:10715-10797), so the callback fires on its result. Starting the session lazily uses `spawn_session` (session.rs:96).
  - `src/data_table/grid_state.rs`:
    - replace the warning at :846-854 with the info line "Changes are written inside the open transaction. Commit or roll back from the toolbar.";
    - `request_save_review` (:805) runs `connection_safety::assess` over the generated statements with the tab's Safety mode. Block → error. Confirm → the review dialog shows the reason and needs the existing Save confirmation.
  - `src/window_egui/render_dialogs.rs`: the transaction toolbar (:1065-1330) shows "N grid changes pending in transaction" until Commit/Rollback.
  - `docs/adr/0001-transaction-mode-session-connection.md`: update the "result grid is meant to be read-only" note.
- Test: inline in grid_state.rs / query_jobs.rs

**Interfaces:**
- Consumes: Task 6.

- [ ] **Step 1: Write failing tests:**
  - `grid_save_in_tx_mode_targets_session`: a tab with `tx_mode` and a fake `SessionHandle` whose channel receiver is inspected. `run_grid_save` sends `ExecuteBatch` and touches no pool.
  - `grid_save_outside_tx_mode_uses_pool` (unchanged path).
  - `grid_review_respects_confirm_writes`.
- [ ] **Step 2:** `cargo test --lib grid_state query_jobs` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Manual check on PG:
  1. Turn manual commit on, edit a cell, and Save. Another connection does not see the change.
  2. Commit → the other connection sees it.
  3. Repeat with Rollback → the change is gone.
- [ ] **Step 6:** Commit `feat(grid): edits in manual-commit tabs join the open transaction`.

### Task 8: Docs

**Files:**
- Modify: `docs/USER_GUIDE.md` (Stop vs Cancel, parameters as binds, environment variables in SQL, grid edits in transactions), `docs/WHATS_NEW.md`, `docs/PROJECTS.md` (`{{var}}` in SQL: non-secret only, checked by Safety mode after substitution).

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(query): stop, parameters, environment variables, grid in transactions`.

---

## Self-review notes

- Spec item 5:
  - "streaming with early stop" → Tasks 1-2. Rows already stream; the gap is that results are only visible at the end, and that Cancel discards them.
  - "parameters as native bind" → Tasks 3-4.
  - "`{{var}}` per environment in the editor" → Task 5. Substitution exists already; the gaps were its ordering against Safety mode, the session path, and visibility.
- Spec item 6 → Tasks 6-7.
- Out of scope: virtual scrolling of results larger than `max_result_rows` (keyset paging through `catalog::select_keyset_sql` is the follow-up), and progressive messages beyond the first early batch.
