# Wave 3F: SQL Server Users & Privileges, Lock Analysis for MySQL and SQL Server

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:**
- The Users & Privileges tab works on SQL Server: logins, database users, roles, and object grants, with create/alter/drop/grant SQL that is valid T-SQL.
- The Process Monitor and Lock Tree work on SQL Server.
- MySQL shows who blocks whom.
- For PostgreSQL, MySQL and SQL Server, a "Lock details" panel lists the locks held and awaited by the selected session.

**Architecture:** The DBA code is already headless and engine-dispatched:
- `user_manager::fetch_user_manager_data` (user_manager.rs:276), `execute_user_manager_command` (:319);
- `dba_monitor::fetch_dba_processes` (dba_monitor.rs:20), `execute_dba_command` (:153).

This plan adds the missing `DatabasePool::MsSQL` arms. They use `driver_mssql::execute_query_multi` (driver_mssql.rs:1078), following `server_metrics::fetch_text_rows` (server_metrics.rs:261), which already handles MsSQL. Each engine's blocking information is parsed into `ProcessInfo.blocked_by`, and the existing generic `build_lock_tree` (dba_monitor.rs:458) draws the tree.

**Tech Stack:** Rust 2024, sqlx 0.9 (PG/MySQL), `mssql-client`/`mssql-driver-pool` 0.20, egui 0.36.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 9 ("Users & Privileges untuk SQL Server; analisa lock MySQL dan SQL Server"). Gap §2.1 row "Users & Privileges tanpa SQL Server; analisa lock hanya PostgreSQL" (`src/user_manager.rs:297`, `src/dba_monitor.rs`).

## Global Constraints

- Comments are in Bahasa Indonesia; UI strings and docs are in English; icons are `ICON_*`; design tokens come from `style::tokens`.
- Every MsSQL call goes through the existing pool (built with `MssqlOptions::from_connection`). No `OFFSET/FETCH` (legacy servers): use `TOP`.
- Identifiers use `schema_objects::sql::quote_ident(&MsSQL, …)` (`[x]`, with `]` doubled). Passwords use `sql_literal` (`N'…'`). Generated SQL is shown in the existing SQL Preview tab before it runs.
- User/role/grant changes and KILL go through the existing confirmation flows, and also through `connection_safety::assess`. Read-only connections can view but not change; today `execute_user_manager_command` has no `assess` call, and Task 2 adds it.
- No DB call from render (the existing `app_impl.rs` jobs at :3025, :3122-3251). No new `block_on`.
- clippy `-D warnings`, rustfmt per file, `cargo test` green.

## Current state (verified on `wave-0`)

- **user_manager.rs**
  - `fetch_user_manager_data` has a catch-all `_ => Err("User and Role Management is not supported…")` at :296-299.
  - `execute_user_manager_command` has no MsSQL arm (:349).
  - The generators already have MsSQL arms: `generate_create_user_sql` (:1592, MsSQL :1669), `generate_alter_password_sql` (:1705, :1728), `generate_drop_user_sql` (:1739, :1752).
  - Bug: with an empty password, the MsSQL create emits `CREATE LOGIN [x] WITHOUT LOGIN;`, which is invalid. `WITHOUT LOGIN` belongs to `CREATE USER`.
  - `generate_object_privilege_diff_sql` (:1763) has PG and MySQL arms only.
  - `sync_grants_for_selected_grantee` (:194) assumes MySQL `'user'@'host'` keys for MySQL only.
  - State: `UserManagerState` (:137). UI: `render_user_manager` (:1868).
- **dba_monitor.rs**
  - `fetch_dba_processes` (:20) has PG (:30), MySQL (:70) and SQLite arms; no MsSQL arm, so it fails with "Database engine not supported…" (:148). `execute_dba_command` (:153) has no MsSQL arm either.
  - The MsSQL processlist SQL (:242-257) and its parser (:384-420, which sets `blocked_by` from `blocking_session_id`) already exist but are never reached.
  - The MySQL parser (:345) never sets `blocked_by`.
  - `get_cancel_query`/`get_kill_query` (:267/:277) cover MsSQL with `KILL`.
  - `agent::ops::running_queries` (agent/ops.rs:577-588) calls `fetch_dba_processes`, so it fails on MsSQL too.
- **Menu:** `DBA: Manage Users & Privileges`, `DBA: Live Process Monitor`, `DBA: Server Dashboard`, `DBA: Deadlock & Lock Tree` (app_menu.rs:114-117). The sidebar `UsersFolder`/`PrivilegesFolder` entries are at sidebar_tree.rs:460-468.
- `docs/DBA_MONITORING.md:18` lists MySQL `data_lock_waits` and MsSQL `sys.dm_tran_locks` as not covered yet.

## Review Focus

1. **A MySQL 5.7 server**, which has no `performance_schema.data_lock_waits`. Lock analysis falls back to `information_schema.INNODB_LOCK_WAITS`. If neither is readable (missing privilege), the process list still loads, and the banner reads "Blocking info unavailable: needs PROCESS privilege / performance_schema". The process list is never empty because of this. Test: `mysql_lock_waits_falls_back_and_never_fails_processlist` (Task 4).
2. **A SQL Server contained database user, or a Windows (`DOMAIN\user`) login.** The list shows them with type "Contained user" / "Windows login". Create/drop SQL never adds `CREATE LOGIN` for a contained user, and quoting keeps the backslash. Test: `mssql_principal_types_parse` and `mssql_drop_contained_user_has_no_login` (Tasks 1-2).
3. **Self-blocking and parallel-worker rows on SQL Server.** `blocking_session_id == session_id` (CXPACKET waits) is not a blocker. The existing parser check `blocking_id != pid` (:402) stays, and the lock tree has no self-loops. Test: `mssql_self_block_is_ignored` (Task 3).
4. **KILL on SQL Server against a system session (session_id ≤ 50) or your own session.** The UI refuses with a message, and no SQL is sent. Test: `mssql_kill_refuses_system_and_own_session` (Task 3).
5. **Grant diff for an object in a non-default schema** (`sales.orders`). The output is `GRANT SELECT ON [sales].[orders] TO [app_reader]`. A revoke of the last privilege emits `REVOKE`, never `DENY`. Test: `mssql_grant_diff_quotes_schema_object` (Task 2).

---

### Task 1: Fetch SQL Server principals, roles and grants

**Files:**
- Modify: `src/user_manager.rs` (new `fetch_mssql_user_data`, arm in `fetch_user_manager_data` :276-299)
- Test: inline (pure parsers over fixture rows)

**Interfaces:**
- Consumes: `driver_mssql::execute_query_multi(pool: Arc<mssql_driver_pool::Pool>, query: &str) -> Result<Vec<(Vec<String>, Vec<Vec<String>>)>, String>` (driver_mssql.rs:1078).
- Produces:
  ```rust
  pub(crate) const MSSQL_PRINCIPALS_SQL: &str;   // sys.server_principals (type S,U,G,E,X; not '##%'), is_disabled, default_database_name, plus sys.database_principals of the current DB with authentication_type_desc
  pub(crate) const MSSQL_ROLE_MEMBERS_SQL: &str; // sys.server_role_members + sys.database_role_members joined to names
  pub(crate) const MSSQL_GRANTS_SQL: &str;       // sys.database_permissions joined to sys.objects/sys.schemas/sys.database_principals; class 1 (object) and 0 (database)
  async fn fetch_mssql_user_data(pool: Arc<mssql_driver_pool::Pool>, database: Option<&str>) -> Result<UserManagerDataPayload, String>;
  fn parse_mssql_principals(headers: &[String], rows: &[Vec<String>]) -> (Vec<UserInfo>, Vec<RoleInfo>);
  fn parse_mssql_grants(headers: &[String], rows: &[Vec<String>]) -> Vec<ObjectPrivilegeEntry>;
  ```
- Mapping into `UserInfo` (:18):
  - `username` is the principal name; `host` stays empty.
  - `attributes` holds "Type" (SQL login / Windows login / Windows group / Contained user / Azure AD), "Disabled", "Default database" and "Mapped login".
  - `member_of` holds role names.
- `RoleInfo` holds server roles (prefix "server: ") and database roles.
- `USE [db]` is sent first when `database` is `Some`; the bound_query.rs:308-316 pattern shows how. Each step is recorded in `executed_queries` (`ExecutedQueryLog`), like the PG/MySQL fetchers.

- [ ] **Step 1: Write failing tests:**
  - `mssql_principal_types_parse`: fixture rows for a SQL login, a Windows login `CORP\ana`, a contained user, and a database role → 3 users + 1 role, with the correct "Type" attributes.
  - `mssql_role_members_attach_to_users`.
  - `mssql_grants_parse_schema_objects`: `sales.orders SELECT GRANT` → entry with object `sales.orders` and privilege `SELECT`.
  - `mssql_grants_skip_system_principals`.
- [ ] **Step 2:** `cargo test --lib user_manager::tests::mssql` → FAIL.
- [ ] **Step 3:** Implement and add the arm `(DatabaseType::MsSQL, DatabasePool::MsSQL(pool))`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(users): list SQL Server logins, users, roles and grants`.

### Task 2: SQL Server changes (create, alter, drop, grant) and Safety

**Files:**
- Modify: `src/user_manager.rs`
  - `generate_create_user_sql` MsSQL arm (:1669);
  - `generate_drop_user_sql` (:1752);
  - `generate_object_privilege_diff_sql` (:1763, new MsSQL arm);
  - `execute_user_manager_command` (:319, MsSQL arm splitting with `schema_objects::exec::split_for_engine(&MsSQL, sql)`; every caller passes the Safety mode).
- Modify: `src/window_egui/app_impl.rs` (:3122-3251: pass `t.connection_safety_mode(conn_id)`; on Confirm show `style::confirm_dialog` with the SQL preview; on Block show an error toast)
- Test: inline

**Interfaces:**
- Produces:
  - `pub async fn execute_user_manager_command(pool: &DatabasePool, query: &str, db_type: &DatabaseType, mode: SafetyMode, confirmed: bool) -> Result<(), String>` (a signature change; update all callers).
  - `NewUserForm` (:70) gains `pub mssql_kind: MssqlPrincipalKind` with `enum MssqlPrincipalKind { SqlLogin, ContainedUser, WindowsLogin }`.
- SQL rules:
  - **SqlLogin:** `CREATE LOGIN [x] WITH PASSWORD = N'…', DEFAULT_DATABASE = [db]`, then `USE [db]; CREATE USER [x] FOR LOGIN [x]`. Server roles use `ALTER SERVER ROLE [r] ADD MEMBER [x]`. Database roles use `ALTER ROLE [r] ADD MEMBER [x]`. `sysadmin` is never added implicitly: the "superuser" checkbox maps to it explicitly.
  - **ContainedUser:** `CREATE USER [x] WITH PASSWORD = N'…'`.
  - **WindowsLogin:** `CREATE LOGIN [CORP\x] FROM WINDOWS`.
  - **Empty password with SqlLogin:** validation error "Password is required for a SQL login". `WITHOUT LOGIN` is only allowed as `CREATE USER [x] WITHOUT LOGIN` (a user without login, kind ContainedUser with an empty password).
  - **Drop:** `DROP USER IF EXISTS [x]`, plus `DROP LOGIN [x]` only when the principal has a login.
  - **Grant diff:** `GRANT|REVOKE <priv> ON [schema].[object] TO|FROM [x]`.

- [ ] **Step 1: Write failing tests:**
  - `mssql_create_sql_login_has_no_without_login`;
  - `mssql_empty_password_sql_login_is_rejected`;
  - `mssql_create_contained_user`;
  - `mssql_windows_login_keeps_backslash`;
  - `mssql_drop_contained_user_has_no_login`;
  - `mssql_grant_diff_quotes_schema_object`;
  - `user_command_blocked_on_read_only` (pure `preflight`-style helper `user_command_verdict(db, sql, mode)`).
- [ ] **Step 2:** `cargo test --lib user_manager` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(users): SQL Server user and grant changes through Safety mode`.

### Task 3: Process Monitor and KILL on SQL Server

**Files:**
- Modify: `src/dba_monitor.rs` (`fetch_dba_processes` :20 and `execute_dba_command` :153 gain MsSQL arms running `get_processlist_query(&MsSQL)` (:242) through `execute_query_multi`, then `parse_processlist_rows` (:287)), `src/window_egui/app_impl.rs` (cancel/kill :3040-3063 check `kill_allowed`)
- Test: inline

**Interfaces:**
- Produces:
  - `pub fn kill_allowed(db_type: &DatabaseType, pid: i64, own_pid: Option<i64>) -> Result<(), &'static str>`. For MsSQL, `pid <= 50` → "System sessions cannot be killed". On every engine, `own_pid == Some(pid)` → "This is Tabular's own session".
  - The processlist query gains `@@SPID AS own_session` so that `own_pid` is known. Also `DbaMonitorState.own_pid: Option<i64>`.

- [ ] **Step 1: Write failing tests:**
  - `mssql_processlist_rows_parse_with_blockers`: fixture with sessions 61 (blocked by 58) and 58 → `build_lock_tree` gives root 58 with child 61.
  - `mssql_self_block_is_ignored`.
  - `mssql_kill_refuses_system_and_own_session`.
- [ ] **Step 2:** `cargo test --lib dba_monitor` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --lib agent::` → PASS (`running_queries` now works on MsSQL).
- [ ] **Step 5:** Commit `feat(dba): SQL Server process monitor and lock tree`.

### Task 4: MySQL blocking analysis

**Files:**
- Modify: `src/dba_monitor.rs` (MySQL arm :70: after the processlist, run the lock-wait query and merge the result)
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  pub(crate) const MYSQL8_LOCK_WAITS_SQL: &str;  // performance_schema.data_lock_waits w JOIN performance_schema.threads t_req/t_blk ON thread ids → PROCESSLIST_ID pairs (waiting_pid, blocking_pid, lock_type, lock_mode, object)
  pub(crate) const MYSQL57_LOCK_WAITS_SQL: &str; // information_schema.INNODB_LOCK_WAITS JOIN INNODB_TRX (trx_mysql_thread_id) for both sides
  pub fn apply_lock_waits(processes: &mut [ProcessInfo], waits: &[(i64 /*waiting*/, i64 /*blocking*/, String /*detail*/)]);
  ```
- Behaviour:
  1. Try the MySQL 8 query; on error, try the 5.7 query; on error, set `DbaMonitorState.status_message = "Blocking info unavailable: needs PROCESS privilege / performance_schema"` and keep the processlist.
  2. Merge: set `blocked_by` (the first blocker), `wait_event = Some(detail)` (for example `RECORD X on shop.orders`), then let the existing post-pass (:439) set `is_blocking`.
  3. Also add `metadata_locks`-based waits (`performance_schema.metadata_locks` with `LOCK_STATUS = 'PENDING'`) to the 8.0 query through `UNION ALL`. DDL waiting on a metadata lock is the most common MySQL "why is it stuck" case.

- [ ] **Step 1: Write failing tests:**
  - `apply_lock_waits_sets_blocked_by_and_detail`;
  - `mysql_lock_waits_falls_back_and_never_fails_processlist`: a pure helper `merge_lock_wait_attempts(results: [Result<Vec<..>, String>; 2]) -> (Vec<..>, Option<String>)` → both errors give an empty list plus the banner text;
  - a gated live MySQL test, `mysql_blocking_is_detected`: two connections, one holds `SELECT … FOR UPDATE` and the other waits; `fetch_dba_processes` reports `blocked_by`.
- [ ] **Step 2:** `cargo test --lib dba_monitor` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Then the live test with `TABULAR_TEST_MYSQL_URL` → PASS.
- [ ] **Step 5:** Commit `feat(dba): MySQL lock waits in the lock tree`.

### Task 5: Lock details panel (PG, MySQL, SQL Server)

**Files:**
- Modify:
  - `src/dba_monitor.rs`: new query builder and fetcher.
  - `render_lock_tree_view` (:1238): a right-hand panel for the selected pid.
  - `DbaAction` (:10) gains `LoadLockDetails(i64)`.
  - `src/window_egui/app_impl.rs`: handle the action in a background job.
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  pub struct LockDetail { pub resource: String, pub mode: String, pub granted: bool, pub object: Option<String> }
  pub fn lock_details_query(db_type: &DatabaseType, pid: i64) -> Option<String>;
  pub async fn fetch_lock_details(pool: &DatabasePool, db_type: &DatabaseType, pid: i64) -> Result<Vec<LockDetail>, String>;
  ```
- Queries:
  - PG: `pg_locks l LEFT JOIN pg_class c ON l.relation = c.oid WHERE l.pid = {pid}`;
  - MySQL 8: `performance_schema.data_locks` joined to `threads` on `PROCESSLIST_ID = {pid}`;
  - MsSQL: `sys.dm_tran_locks WHERE request_session_id = {pid}` with `OBJECT_NAME(resource_associated_entity_id)` for OBJECT resources;
  - SQLite: `None`.

  `pid` is an `i64` formatted with `{}`; there is never string interpolation.
- `DbaMonitorState` gains `lock_details: Option<(i64, Result<Vec<LockDetail>, String>)>`.

- [ ] **Step 1: Write failing tests:** `lock_details_query_per_engine` (PG contains `pg_locks`, MsSQL contains `dm_tran_locks`, SQLite `None`) and `parse_mssql_lock_details`.
- [ ] **Step 2:** `cargo test --lib dba_monitor` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui` → PASS.
- [ ] **Step 5:** Commit `feat(dba): lock details for the selected session`.

### Task 6: UI for SQL Server principals, and docs

**Files:**
- Modify:
  - `src/user_manager.rs` `render_user_manager` (:1868):
    - for MsSQL, hide the Host column;
    - show a "Type" column;
    - add the principal kind selector to Create User (`MssqlPrincipalKind`);
    - put the server and database role lists in two groups.
  - Verify that `src/window_egui/sidebar_tree.rs:460-468` shows the Users/Privileges folders for MsSQL connections (the tree loader decides that); add MsSQL there if missing.
  - `docs/DBA_MONITORING.md`: remove the "not yet covered" line at :18 and describe MySQL/MsSQL blocking and lock details.
  - `docs/USER_GUIDE.md`, `docs/WHATS_NEW.md`.
- Test: inline (`user_columns_for(db_type)` pure helper)

- [ ] **Step 1: Write the failing test** `mssql_user_columns_have_type_not_host`.
- [ ] **Step 2:** `cargo test --lib user_manager` → FAIL.
- [ ] **Step 3:** Implement and write the docs.
- [ ] **Step 4:** → PASS. Then `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 5:** Manual check against SQL Server 2019 (docker):
  1. Create a SQL login with a database role, then grant SELECT on `dbo.t`.
  2. Revoke it, then drop the login.
  3. In two sessions, one holds a lock and one waits. The Lock Tree shows the blocker; Lock details lists `KEY`/`X` locks.
- [ ] **Step 6:** Commit `feat(users): SQL Server principals UI; docs`.

---

## Self-review notes

- Spec coverage:
  - Users & Privileges for SQL Server → Tasks 1, 2 and 6.
  - Lock analysis for MySQL → Task 4.
  - Lock analysis for SQL Server → Task 3; Task 5 adds a details panel for all three engines.
- Not in scope: SQL Server Agent jobs, Extended Events deadlock graph history, and PG `pg_blocking_pids()` rewrite (the current PG query works; switching is optional).
