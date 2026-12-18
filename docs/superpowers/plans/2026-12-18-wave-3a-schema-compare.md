# Wave 3A: Full Schema Compare (forward and rollback scripts)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Compare two databases on columns, primary keys, indexes, foreign keys, check constraints, views, routines and triggers, then generate a forward script and a rollback script. This one feature replaces the old Schema Diff dialog and makes the README claim true.

**Architecture:** A new headless module `src/schema_compare/` holds four pieces:
- a schema model (`SchemaModel`);
- one catalog-wide fetch per object kind per engine, run through the existing `data_transfer::catalog::Endpoint`;
- a pure diff, `diff_schema`;
- a pure script generator, `migration_script`.

The rollback script is not a separate generator. It is `migration_script(diff_schema(target, source))`: the script that turns the migrated shape back into the original target shape. Anything it cannot restore, such as data in a dropped column, becomes a warning. A new **Schema Compare** tab (`src/window_egui/schema_compare_{ui,jobs}.rs`) runs the compare as a background job. It replaces the legacy dialog (`render_schema_diff_dialog`, render_dialogs.rs:1722), which today calls `block_on` from the render path. Wave 3B (migrations) consumes `MigrationScript`.

**Tech Stack:** Rust 2024, eframe/egui 0.36, sqlx 0.9 (PG/MySQL/SQLite), `mssql-client` 0.20 via `driver_mssql::execute_query_multi`, existing `catalog::Endpoint`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 3 ("Schema compare lengkap: indeks, FK, constraint, view, routine, trigger; skrip maju dan rollback (menjadikan klaim README benar); satu fitur menggantikan dialog Schema Diff lama"), gap table §2.1 row "Schema compare hanya kolom + PK".

## Global Constraints

- Comments and doc comments are in Bahasa Indonesia. UI strings and user docs are in English (`tests/ui_english_strings.rs`).
- Icons come from `egui_icons::icons::ICON_*`, never emoji (`tests/ui_glyph_coverage.rs`). Spacing, text size and radius come from `style::tokens`; status colours come from `style::Tone`.
- Headless code (`src/schema_compare/`) never depends on `window_egui` and never takes `&mut Tabular`. It takes `&Endpoint`, `&ConnectionConfig` and plain data.
- No network or DB call from a render path. Use `Tabular::spawn_then` (`window_egui/ui_tasks.rs:52`) and render a placeholder. `tests/no_block_on_in_ui.rs` must stay green. Lower `tests/block_on_baseline.txt` when the legacy dialog's `block_on` (render_dialogs.rs:1918) is removed.
- Identifiers are quoted with `schema_objects::sql::{quote_ident, quote_qualified}`. Statements are split with `schema_objects::exec::split_for_engine` (MsSQL `GO`), which builds on `connection::sql::split_sql_segments`.
- Every statement applied to a database first goes through `connection_safety::assess(db, sql, mode)`. `Block` stops the run. `Confirm` needs the user's explicit confirmation in the UI. A script that drops anything also needs `style::type_to_confirm` with the target database name.
- MsSQL calls pass `MssqlOptions::from_connection` (via the existing pool helpers). Do not emit `OFFSET/FETCH`.
- A failed apply is never reported as success. Partial application on MySQL (non-transactional DDL) is reported statement by statement.
- New user-facing features get a menu bar entry in `src/window_egui/app_menu.rs` `MENUS`, and so a palette command handled in `run_extra_command` (:661).
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` (format touched files with `rustfmt --edition 2024 <file>`), and `cargo test` must all pass.

## Current state (verified on `wave-0`)

| Piece | Where | Note |
|---|---|---|
| Column/PK diff, forward script | `src/data_transfer/compare_structure.rs` (`diff_structure` :142, `structure_sync_statements` :268, `compare_database_structure` :494) | Reused for column diffs and type matching (`types_match` :115, private; make it `pub(crate)`) |
| Legacy dialog | `render_schema_diff_dialog` render_dialogs.rs:1722; `compute_schema_diff` connection/metadata/ddl.rs:1016 (`fetch_schema_columns` :940); state `SchemaDiffState` etc. models/structs.rs:2811+; fields `show_schema_diff_dialog`/`schema_diff_state`/`schema_diff_receiver` window_egui/mod.rs:971-974; call app_impl.rs:5106 | Column names and types only, no MsSQL, `block_on` in render. Removed in Task 8 |
| Menu / palette | app_menu.rs:105 `Item("Schema Diff…", "Database: Schema Diff", None)`; palette description :214; handler :716; sidebar request sidebar_tree.rs:3222 → `schema_diff_request` (structs.rs:2694) | Re-pointed in Task 8 |
| Endpoint | `data_transfer::catalog::Endpoint` (catalog.rs:25): `connect()` :62, `query(&str) -> Result<ResultSet,String>` :82, `execute(&[String])` :89, `execute_atomic` :113 | `ResultSet { headers, rows: Vec<Vec<String>> }` (schema_objects/exec.rs:14) |
| Object source queries | `schema_objects::catalog::routine_source_query` (:152), `foreign_keys_query` (:428), `check_constraints_query` (:500), `table_triggers_query` (:524); `object_export::list_objects_sql` (:86), `table_ddl` (:461), `object_source` (:509, private) | Per-object, per-table queries. Task 1 adds catalog-wide queries so a 500-table schema needs a handful of round trips |
| DDL builders | `schema_objects::sql`: `add_foreign_key_sql` (:607), `drop_constraint_sql` (:661), `add_check_sql` (:687), `drop_trigger_sql` (:720), `drop_view_sql` (:562) | No create/drop index builder yet (Task 4 adds it) |
| Structure mode in Compare dialog | `window_egui/transfer_compare_ui.rs` ("Apply to Target…" :1586, `execute_atomic` :1748-1762) | Has **no** `connection_safety::assess`. Task 6 fixes this. The table-level Structure mode stays |
| README claims | README.md:92, :439, :505 ("indexes, foreign keys, views and rollback scripts are not compared yet") | Rewritten in Task 9 |

## Review Focus

1. **Rollback after a dropped column.** The forward script drops `orders.note`, and the rollback re-adds it. The rollback must re-create the column, carry a `-- warning: data in orders.note is not restored` line, and the UI must show that warning before Apply. Test: `rollback_warns_about_dropped_column_data` (Task 5).
2. **The same schema on both sides gives an empty diff.** This must hold even when the engine reformats definitions: MySQL `DEFINER=` clauses, PG `pg_get_viewdef` whitespace, trailing semicolons, keyword case. Comparing a database with itself must never show "changed" views or routines. Test: `definition_normalization_ignores_formatting` (Task 3) plus the round-trip test in Task 5.
3. **Dependency order.** A view that depends on a dropped column, or an FK that points at a table created in the same script, must apply in one run. Forward order: drop triggers → drop views → drop FKs → drop indexes → table create/alter/drop → indexes → FKs → checks → views → routines → triggers. Test: `script_orders_objects_by_dependency` (Task 4).
4. **Cross-engine compare** (MySQL source, PG target). Tables, columns, indexes and FKs translate. Views, routines and triggers do not; they appear as `-- manual:` lines with the object name, never as source-dialect DDL run against the target. Test: `cross_engine_definitions_become_manual_lines` (Task 4).
5. **Apply on a Read-only or Production connection.** Read-only blocks before the first statement. Confirm-writes (the Production default) asks once with the statement count. Nothing runs without `assess`, and that now includes the old Compare dialog's "Apply to Target…". Tests: `apply_blocks_on_read_only`, `apply_requires_confirmation_in_confirm_writes` (Task 6).

---

### Task 1: Schema model and catalog-wide queries

**Files:**
- Create: `src/schema_compare/mod.rs` (register `pub mod schema_compare;` in `src/lib.rs` next to `pub mod schema_objects;`), `src/schema_compare/model.rs`, `src/schema_compare/catalog_sql.rs`
- Test: inline `#[cfg(test)]` in both files

**Interfaces:**
- Produces (model.rs; all `Clone, Debug, PartialEq, Serialize, Deserialize`):
  ```rust
  pub enum ObjectKind { Table, Column, PrimaryKey, Index, ForeignKey, Check, View, Routine, Trigger }
  pub struct ColumnDef { pub name: String, pub data_type: String, pub nullable: bool, pub default: Option<String> }
  pub struct IndexDef { pub name: String, pub columns: Vec<String>, pub unique: bool, pub method: Option<String> }
  pub struct FkDef { pub name: String, pub columns: Vec<String>, pub ref_table: String, pub ref_columns: Vec<String>, pub on_delete: Option<String>, pub on_update: Option<String> }
  pub struct CheckDef { pub name: String, pub expression: String }
  pub struct TableDef { pub name: String, pub columns: Vec<ColumnDef>, pub primary_key: Vec<String>, pub indexes: Vec<IndexDef>, pub foreign_keys: Vec<FkDef>, pub checks: Vec<CheckDef> }
  pub enum RoutineKind { Procedure, Function }
  pub struct DefinitionDef { pub name: String, pub table: Option<String>, pub routine_kind: Option<RoutineKind>, pub definition: String }
  pub struct SchemaModel { pub db: DatabaseType, pub database: Option<String>, pub schema: Option<String>,
      pub tables: BTreeMap<String, TableDef>, pub views: BTreeMap<String, DefinitionDef>,
      pub routines: BTreeMap<String, DefinitionDef>, pub triggers: BTreeMap<String, DefinitionDef> }
  ```
  Map keys are the object name (schema-qualified only when it is not the default schema). Index lists exclude the PK index.
- Produces (catalog_sql.rs; each returns `None` when the engine has no such object):
  ```rust
  pub fn indexes_sql(db: &DatabaseType, database: Option<&str>, schema: Option<&str>) -> Option<String>;      // cols: table, index, column, seq, unique, method
  pub fn foreign_keys_sql(db: &DatabaseType, database: Option<&str>, schema: Option<&str>) -> Option<String>; // cols: table, name, column, ref_table, ref_column, seq, on_delete, on_update
  pub fn checks_sql(db: &DatabaseType, database: Option<&str>, schema: Option<&str>) -> Option<String>;       // cols: table, name, expression
  pub fn primary_keys_sql(db: &DatabaseType, database: Option<&str>, schema: Option<&str>) -> Option<String>; // cols: table, column, seq
  pub fn views_sql(db: &DatabaseType, database: Option<&str>, schema: Option<&str>) -> Option<String>;        // cols: name, definition
  pub fn routines_sql(db: &DatabaseType, database: Option<&str>, schema: Option<&str>) -> Option<String>;     // cols: name, kind, definition
  pub fn triggers_sql(db: &DatabaseType, database: Option<&str>, schema: Option<&str>) -> Option<String>;     // cols: name, table, definition
  ```
- Engine sources. Literals go through `schema_objects::sql::sql_literal`:
  - PostgreSQL: `pg_index`/`pg_class`/`pg_am` (`indisprimary = false`), `pg_constraint` (`contype` f/c/p, `confdeltype`/`confupdtype` mapped to text), `pg_get_viewdef(c.oid, true)`, `pg_get_functiondef(p.oid)` (`prokind` f/p), `pg_get_triggerdef(t.oid)` (`NOT tgisinternal`).
  - MySQL: `information_schema.STATISTICS` (excluding `PRIMARY`), `KEY_COLUMN_USAGE` joined with `REFERENTIAL_CONSTRAINTS`, `CHECK_CONSTRAINTS` (8.0.16+; on older servers the query errors and the fetcher treats that as "no checks"), `VIEWS.VIEW_DEFINITION`, `ROUTINES.ROUTINE_DEFINITION` (wrapped into a `CREATE` text by the fetcher via `SHOW CREATE`, see Task 2), `TRIGGERS`.
  - MsSQL: `sys.indexes`/`sys.index_columns` (`is_primary_key = 0`, `type > 0`), `sys.foreign_keys`/`sys.foreign_key_columns`, `sys.check_constraints`, `OBJECT_DEFINITION(object_id)` for `sys.views`, `sys.procedures`, `sys.objects WHERE type IN ('FN','IF','TF')`, `sys.triggers`.
  - SQLite: return `None` for all of these. SQLite is fetched per table with pragmas in Task 2.

- [ ] **Step 1: Write failing tests** in catalog_sql.rs:
  - `pg_queries_target_system_catalogs`: `indexes_sql(&PostgreSQL, None, Some("public"))` contains `pg_index` and `'public'`, and does not contain `indisprimary = true`.
  - `mysql_queries_filter_database`: `foreign_keys_sql(&MySQL, Some("shop"), None)` contains `REFERENTIAL_CONSTRAINTS` and `'shop'`.
  - `mssql_queries_use_object_definition`: `views_sql` and `routines_sql` both contain `OBJECT_DEFINITION`.
  - `literals_are_escaped`: `indexes_sql(&MySQL, Some("a'b"), None)` contains `'a''b'`.
  - `sqlite_and_nosql_have_no_catalog_query`: SQLite, Redis and MongoDB give `None` for every function.
- [ ] **Step 2:** `cargo test --lib schema_compare::catalog_sql` → FAIL (module missing).
- [ ] **Step 3:** Implement model.rs and catalog_sql.rs.
- [ ] **Step 4:** Run the same command → PASS.
- [ ] **Step 5:** Commit `feat(schema-compare): schema model and catalog queries`.

### Task 2: Fetch a whole schema through an Endpoint

**Files:**
- Create: `src/schema_compare/fetch.rs`
- Modify: `src/connection/live_db_tests.rs` (two env-gated tests)
- Test: inline `#[cfg(test)]` (SQLite in-memory) and live tests

**Interfaces:**
- Consumes: Task 1, `catalog::{Endpoint, list_tables, fetch_columns}` (catalog.rs:293, :383).
- Produces:
  ```rust
  pub struct FetchScope { pub kinds: BTreeSet<ObjectKind>, pub table_filter: Option<String> /* glob, e.g. "order*" */ }
  impl Default for FetchScope // all kinds, no filter
  pub async fn fetch_schema(ep: &Endpoint, scope: &FetchScope, cancel: &AtomicBool) -> Result<SchemaModel, String>;
  ```
- Behaviour:
  - Tables come from `catalog::list_tables` and columns from `catalog::fetch_columns`, mapped into `ColumnDef`. `SourceColumn` has no default, so `default` is filled from `information_schema.COLUMNS.COLUMN_DEFAULT` / `pg_get_expr` in one extra catalog query (add `column_defaults_sql` to catalog_sql.rs with the same shape as Task 1).
  - SQLite runs per table:
    - `PRAGMA index_list` + `PRAGMA index_info`, skipping `origin = 'pk'`;
    - `PRAGMA foreign_key_list`;
    - `sqlite_master` (`type IN ('view','trigger')`) for views and triggers;
    - no routines;
    - checks parsed out of `sqlite_master.sql` with `CONSTRAINT name CHECK (...)`. Unnamed checks get the name `check_<n>`.
  - MySQL routines: `ROUTINES` gives the names, then `SHOW CREATE PROCEDURE|FUNCTION` (the `routine_source_query` pattern) gives the full text.
  - The cancel flag is checked between queries and per SQLite table.
  - A catalog query that fails because the server is too old (MySQL `CHECK_CONSTRAINTS` before 8.0.16) leaves that kind empty and is logged with `log::warn!("[SCHEMA_COMPARE] ...")`. Any other error returns `Err`.

- [ ] **Step 1: Write failing tests:**
  - `fetch_sqlite_schema_reads_all_kinds` (tokio, in-memory SQLite through `Endpoint::new(..).connect()`, the same fixture style as compare_structure.rs:843). Schema:
    - tables `users(id pk, email unique)` and `orders(id pk, user_id references users(id) on delete cascade, total check (total >= 0))`;
    - `create index orders_user on orders(user_id)`;
    - view `v_orders`;
    - trigger `trg_orders` on orders.

    Assert: 2 tables; `orders.indexes == [orders_user(user_id)]`; `orders.foreign_keys[0].ref_table == "users"` with `on_delete == Some("CASCADE")`; one check whose expression contains `total >= 0`; view and trigger present; `routines` empty.
  - `fetch_respects_kinds_and_filter`: `kinds = {Table, Column}` and `table_filter = Some("ord*")` → only `orders`, no indexes, no views.
  - `fetch_stops_when_cancelled`: with the flag already set → `Err("Cancelled")`.
  - Live tests (gated like the existing tests in `live_db_tests.rs`): `pg_fetch_schema_reads_indexes_fks_views_routines` and `mysql_fetch_schema_reads_indexes_fks_views_routines`. Each creates a throwaway schema, fetches it, asserts counts, then drops the schema.
- [ ] **Step 2:** `cargo test --lib schema_compare::fetch` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. With the env vars set, also run `TABULAR_TEST_PG_URL=... cargo test --lib live_db_tests::pg_fetch_schema` → PASS.
- [ ] **Step 5:** Commit `feat(schema-compare): fetch indexes, keys, checks, views, routines and triggers`.

### Task 3: Pure diff with definition normalization

**Files:**
- Create: `src/schema_compare/diff.rs`
- Modify: `src/data_transfer/compare_structure.rs:115` (`types_match` → `pub(crate)`)
- Test: inline

**Interfaces:**
- Consumes: Task 1 model, `compare_structure::diff_structure` (:142) for columns and PK.
- Produces:
  ```rust
  #[derive(Clone, Debug, Default, Serialize, Deserialize)]
  pub struct SchemaCompareOptions { pub case_insensitive_names: bool, pub ignore_whitespace: bool /* default true */,
      pub compare_nullability: bool /* default true */, pub ignore_index_names: bool, pub ignore_columns: Vec<String> }
  pub enum ChangeKind { Create, Drop, Alter }
  pub struct ObjectKey { pub kind: ObjectKind, pub table: Option<String>, pub name: String }
  pub struct SchemaChange { pub key: ObjectKey, pub kind: ChangeKind, pub details: Vec<String> /* English, shown in UI */,
      pub source: Option<ObjectSnapshot>, pub target: Option<ObjectSnapshot> }
  pub enum ObjectSnapshot { Table(TableDef), Column(ColumnDef), Index(IndexDef), ForeignKey(FkDef), Check(CheckDef), Definition(DefinitionDef), PrimaryKey(Vec<String>) }
  pub struct SchemaDiff { pub source_db: DatabaseType, pub target_db: DatabaseType, pub changes: Vec<SchemaChange> }
  impl SchemaDiff { pub fn is_empty(&self) -> bool; pub fn count(&self, kind: ObjectKind) -> usize }
  pub fn diff_schema(source: &SchemaModel, target: &SchemaModel, opts: &SchemaCompareOptions) -> SchemaDiff;
  pub fn normalize_definition(db: &DatabaseType, text: &str, ignore_whitespace: bool) -> String;
  ```
- Matching rules:
  - Indexes match by name. With `ignore_index_names`, they match by `(columns, unique)` instead.
  - FKs match by `(columns, ref_table, ref_columns)`, so renamed constraints are not churned; a changed `on_delete` gives Alter.
  - Checks match by normalized expression.
  - Definitions match by name and are compared after `normalize_definition`. That function:
    - collapses whitespace runs to one space outside quotes;
    - trims trailing `;`;
    - strips MySQL `DEFINER=`…`@`… and `SQL SECURITY DEFINER`;
    - strips PG `CREATE OR REPLACE` vs `CREATE` differences;
    - lowercases keywords only outside quotes.
- Changes are sorted by `(kind order, table, name)` so the UI and tests are deterministic.

- [ ] **Step 1: Write failing tests:**
  - `identical_models_have_no_changes`.
  - `detects_index_fk_check_changes`: the target lacks an index, has an extra FK, and has a check with a different expression → Create Index, Drop FK, Alter Check.
  - `fk_rename_is_not_a_change`: same columns, different constraint name → no change.
  - `ignore_index_names_matches_by_columns`.
  - `definition_normalization_ignores_formatting`. MySQL view text ``CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW v AS select 1;`` equals `CREATE VIEW v AS SELECT 1`; a whitespace-only difference in a PG function body is equal; a different string literal `'a'` vs `'b'` is not equal.
  - `column_changes_reuse_structure_diff`: a type change `int` → `bigint` gives Alter Column with details `["Type: int → bigint"]`.
- [ ] **Step 2:** `cargo test --lib schema_compare::diff` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --lib compare_structure` still passes.
- [ ] **Step 5:** Commit `feat(schema-compare): diff all object kinds`.

### Task 4: Forward script per dialect, in dependency order

**Files:**
- Create: `src/schema_compare/script.rs`
- Modify: `src/schema_objects/sql.rs` (add `create_index_sql`, `drop_index_sql`, `drop_foreign_key_sql`, `drop_routine_sql`)
- Test: inline in both

**Interfaces:**
- Consumes: Task 3 `SchemaDiff`, `compare_structure::structure_sync_statements` (:268) for column-level DDL, existing builders `add_foreign_key_sql` (:607), `drop_constraint_sql` (:661), `add_check_sql` (:687), `drop_trigger_sql` (:720), `drop_view_sql` (:562), `types::create_table_sql`.
- Produces:
  ```rust
  // schema_objects/sql.rs
  pub fn create_index_sql(db: &DatabaseType, table: &str, name: &str, columns: &[String], unique: bool, method: Option<&str>) -> String;
  pub fn drop_index_sql(db: &DatabaseType, table: &str, name: &str) -> String; // MySQL/MsSQL need `ON table`; PG/SQLite do not
  pub fn drop_foreign_key_sql(db: &DatabaseType, table: &str, name: &str) -> String; // MySQL: DROP FOREIGN KEY; others: DROP CONSTRAINT; SQLite: "-- manual: ..." comment
  pub fn drop_routine_sql(db: &DatabaseType, name: &str, kind: RoutineKind) -> String;
  // schema_compare/script.rs
  pub struct ScriptOptions { pub include_drops: bool /* default false */, pub kinds: BTreeSet<ObjectKind> }
  pub struct MigrationScript { pub statements: Vec<String>, pub warnings: Vec<String>, pub manual: Vec<String> }
  impl MigrationScript {
      pub fn render(&self, db: &DatabaseType) -> String; // MsSQL appends GO after routines/triggers/views; MySQL wraps routines/triggers in DELIMITER ;; like object_export::object_source
      pub fn has_drops(&self) -> bool;
  }
  pub fn forward_script(diff: &SchemaDiff, opts: &ScriptOptions) -> MigrationScript;
  ```
- Rules:
  - The ordering is the one in Review Focus 3.
  - Alter of a view, routine or trigger is drop + create, except PG views and functions, which use `CREATE OR REPLACE` when the column list is unchanged. A view is always dropped and re-created when one of its base tables' columns changes.
  - SQLite cannot alter FKs or checks in place. These become `manual` lines (`-- manual: rebuild table orders to change foreign keys`), never fake DDL.
  - With `source_db != target_db`, views, routines and triggers go to `manual` with their names.
  - With `include_drops == false`, Drop changes are listed in `manual` as `-- skipped drop: ...`.
  - Every DDL statement is a separate entry in `statements`, without a trailing separator.

- [ ] **Step 1: Write failing tests:**
  - In sql.rs: `create_and_drop_index_per_dialect`. PG gives `CREATE UNIQUE INDEX "ux" ON "t" ("a", "b")`; MySQL gives `DROP INDEX `ux` ON `t``; MsSQL gives `DROP INDEX [ux] ON [t]`.
  - `drop_foreign_key_per_dialect`.
  - In script.rs: `script_orders_objects_by_dependency`. A diff with Drop View `v`, Alter Column `t.a`, Create FK `t → u`, Create table `u` and Create View `v` produces statements in exactly this order: `DROP VIEW`, `CREATE TABLE u`, `ALTER TABLE t ...`, `ALTER TABLE t ADD CONSTRAINT ... FOREIGN KEY`, `CREATE VIEW`.
  - `drops_are_skipped_unless_enabled`.
  - `cross_engine_definitions_become_manual_lines`: a MySQL→PG diff with a changed view leaves the view out of `statements` and puts one `manual` entry naming it.
  - `sqlite_fk_change_is_manual`.
  - `render_wraps_mysql_routines_and_mssql_go`.
- [ ] **Step 2:** `cargo test --lib schema_compare::script schema_objects::sql` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(schema-compare): forward script in dependency order`.

### Task 5: Rollback script and round trip

**Files:**
- Modify: `src/schema_compare/script.rs`, `src/schema_compare/mod.rs`
- Test: inline (SQLite in-memory round trip)

**Interfaces:**
- Consumes: Tasks 2-4.
- Produces:
  ```rust
  pub struct ScriptPair { pub up: MigrationScript, pub down: MigrationScript }
  /// `down` = forward_script(diff_schema(source, target)), plus warnings for data `up` destroys.
  pub fn script_pair(source: &SchemaModel, target: &SchemaModel, opts: &SchemaCompareOptions, script: &ScriptOptions) -> ScriptPair;
  ```
- Data-loss warnings, added to `down.warnings`, one per object:
  - a column or table dropped in `up`: `"Data in orders.note is not restored by the rollback"`;
  - a type narrowed in `up` (`types_match` false and the source type is shorter or less precise, per `parse_type` → `Logical` size): `"orders.total was narrowed; values may have been truncated"`.
- `up.warnings` lists the same drops as `"Drops data: orders.note"`.

- [ ] **Step 1: Write failing tests:**
  - `round_trip_up_then_down_restores_target` (tokio, SQLite). Make two in-memory databases A (source) and B (target) that differ in a column, an index, a view and a trigger.
    1. Compute `script_pair(A, B)`.
    2. Execute `up.statements` on B with `Endpoint::execute`.
    3. Fetch B, then `diff_schema(A, B').is_empty()`.
    4. Execute `down.statements` on B'.
    5. Fetch again, then `diff_schema(B_original, B'').is_empty()`.
  - `rollback_warns_about_dropped_column_data`: `include_drops = true`; `up` drops `orders.note`; `down.statements` has `ADD COLUMN "note"`, and `down.warnings` contains `Data in orders.note is not restored by the rollback`.
- [ ] **Step 2:** `cargo test --lib schema_compare::script::round_trip` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(schema-compare): rollback script with data-loss warnings`.

### Task 6: Safe headless apply (and fix the old Compare dialog)

**Files:**
- Create: `src/schema_compare/apply.rs`
- Modify: `src/window_egui/transfer_compare_ui.rs` ("Apply to Target…" :1586 and the apply job :1748-1762 call `schema_compare::apply::preflight` first)
- Test: inline

**Interfaces:**
- Consumes: `connection_safety::{assess, SafetyMode, Verdict}` (connection_safety.rs:25, :84, :125), `Endpoint::{execute, execute_atomic}`.
- Produces:
  ```rust
  pub struct Preflight { pub blocked: Option<String>, pub confirmations: Vec<(String /*title*/, String /*reason*/)>, pub statement_count: usize, pub has_drops: bool }
  pub fn preflight(db: &DatabaseType, statements: &[String], mode: SafetyMode) -> Preflight;
  pub struct ApplyReport { pub applied: usize, pub failed: Option<(usize, String /*sql*/, String /*error*/)>, pub atomic: bool }
  /// `confirmed` must be true when `preflight` returned confirmations; otherwise Err without running anything.
  pub async fn apply_statements(ep: &Endpoint, statements: &[String], mode: SafetyMode, confirmed: bool) -> Result<ApplyReport, String>;
  pub fn transactional_ddl(db: &DatabaseType) -> bool; // PG, SQLite, MsSQL true; MySQL false
  ```
- `apply_statements` calls `preflight` itself again and refuses on `blocked`, so a UI bug cannot skip the check. Transactional engines use `execute_atomic`. MySQL runs the statements one by one and stops at the first error, reporting `applied` so far.

- [ ] **Step 1: Write failing tests:**
  - `apply_blocks_on_read_only`: `SafetyMode::ReadOnly` with `CREATE INDEX ...` → `Err`, and the SQLite table has no new index.
  - `apply_requires_confirmation_in_confirm_writes`: `ConfirmWrites` with `confirmed = false` → `Err`; with `true` → `Ok(applied == n)`.
  - `apply_reports_failing_statement_on_sqlite_and_rolls_back`: the second statement fails → `failed == Some((1, ..))`, `atomic == true`, and the first statement's effect is gone.
  - `preflight_flags_drops`.
- [ ] **Step 2:** `cargo test --lib schema_compare::apply` → FAIL.
- [ ] **Step 3:** Implement. In transfer_compare_ui.rs:
  - run `preflight` with `t.connection_safety_mode(target_conn_id)` before opening `confirm_apply`;
  - show `blocked` as an error toast;
  - show the confirmation reasons in the existing confirm dialog;
  - pass `confirmed = true` only from its OK button.
- [ ] **Step 4:** → PASS. `cargo test --lib transfer_compare` still passes.
- [ ] **Step 5:** Commit `feat(schema-compare): safety-checked apply; compare dialog apply goes through assess`.

### Task 7: Schema Compare tab

**Files:**
- Create: `src/window_egui/schema_compare_ui.rs`, `src/window_egui/schema_compare_jobs.rs` (register both in `src/window_egui/mod.rs`)
- Modify: `src/models/structs.rs` (`QueryTab.schema_compare_state: Option<crate::window_egui::schema_compare_ui::SchemaCompareTabState>` next to `compare_state` :2017; default `None` at :3317), `src/window_egui/app_impl.rs` (dispatch next to the Compare/Tests dispatch), `src/window_egui/split_view.rs` (`pane_capable` includes this kind), `src/session_restore.rs` (descriptor kind `"schema_compare"` storing both endpoints and options, never `ConnectionConfig`), `src/window_egui/background_tasks.rs` (`TaskOwner::Compare` reused)
- Test: inline in schema_compare_ui.rs (pure helpers only)

**Interfaces:**
- Consumes: Tasks 2-6.
- Produces:
  ```rust
  pub struct CompareSide { pub connection_id: Option<i64>, pub database: Option<String>, pub schema: Option<String> }
  pub struct SchemaCompareTabState { pub source: CompareSide, pub target: CompareSide, pub options: SchemaCompareOptions, pub script_opts: ScriptOptions,
      pub status: CompareStatus, pub result: Option<(SchemaDiff, ScriptPair)>, pub selected: Option<usize>, pub filter: String, pub show_down: bool }
  pub enum CompareStatus { Idle, Running { started: Instant }, Done, Error(String), Applying, Applied(ApplyReport) }
  pub(crate) fn open_schema_compare_tab(t: &mut Tabular, source: Option<(i64, Option<String>)>); // create_new_tab + set state (pattern integration_test_ui.rs:170)
  pub(crate) fn start_compare(t: &mut Tabular, tab_id: usize); // spawn_then: connect both endpoints, fetch_schema x2 (concurrently with tokio::join!), script_pair
  pub(crate) fn start_apply(t: &mut Tabular, tab_id: usize, down: bool);
  fn change_rows(diff: &SchemaDiff, filter: &str) -> Vec<usize>; // pure, tested
  ```
- Layout:
  - Toolbar: Source and Target pickers (connection → database → schema), a Compare button, and option toggles.
  - Left: the change tree grouped by `ObjectKind`, with Create/Drop/Alter tone badges and counts.
  - Right: details for the selection. Definitions show a text diff: `ai_query_fix::line_diff(old, new)` (ai_query_fix.rs:145, LCS per line), mapped to `git::diff::DiffRow` (git/diff.rs:22) and drawn with `git_diff_view::render_diff(ui, id, &rows, true, Some(400))` (git_diff_view.rs:168).
  - Bottom: the script viewer with an "Up / Down" switch, plus:
    - Copy;
    - "Open in Editor" (a new SQL tab on the target connection; it runs through the normal editor safety path);
    - "Save Script…" (an rfd dialog gated `#[cfg(not(target_os = "ios"))]`);
    - "Apply to Target…".
- Apply flow:
  1. Run `preflight`.
  2. Blocked → error toast.
  3. Confirmations or drops → `style::confirm_dialog` listing the statement count and the warnings. With drops it also needs `type_to_confirm` with the target database name.
  4. `start_apply`.
- Results are applied by tab id (`iter_mut().find(|q| q.id == tab_id)`).

- [ ] **Step 1: Write failing tests:** `change_rows_filters_by_name_and_kind` (filter `"idx"` keeps only index changes whose name contains it) and `compare_side_label_hides_credentials` (the label comes from the connection name and database, never `ConnectionConfig` fields).
- [ ] **Step 2:** `cargo test --lib schema_compare_ui` → FAIL.
- [ ] **Step 3:** Implement the tab, jobs, dispatch and session descriptor.
- [ ] **Step 4:** → PASS. Then `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui` → PASS.
- [ ] **Step 5:** Manual check. Compare two local SQLite files that differ in an index and a view. The tab shows 2 changes. Switching to Down shows the inverse statements. Apply to Target followed by Compare again shows "No differences".
- [ ] **Step 6:** Commit `feat(schema-compare): Schema Compare tab`.

### Task 8: Remove the legacy Schema Diff dialog and re-point every entry

**Files:**
- Modify:
  - `src/window_egui/app_menu.rs`: :105 becomes `Item("Schema Compare…", "Database: Schema Compare", None)`; palette text at :214; the handler at :716 calls `schema_compare_ui::open_schema_compare_tab(t, t.menu_target_or_hint()…)`. Keep `"Database: Schema Diff"` as an alias arm that does the same, for saved keymaps.
  - `src/window_egui/sidebar_tree.rs:3222` (the context menu label becomes "Schema Compare…" and opens the tab with that connection/database as source).
  - `src/window_egui/render_dialogs.rs` (delete `render_schema_diff_dialog` :1722 to its end).
  - `src/window_egui/app_impl.rs:5106` (delete the call).
  - `src/connection/metadata/ddl.rs` (delete `compute_schema_diff` :1016 and `fetch_schema_columns` :940 when they have no other caller; check with grep first).
  - `src/models/structs.rs` (delete `SchemaDiffStatus`, the legacy `ColumnDiff`, `TableDiff`, `DiffStatus`, `SchemaDiffResult`, `SchemaDiffState` from :2811, plus the `schema_diff_request` slot at :2694 once it is replaced by a direct call).
  - `src/window_egui/mod.rs:971-974` and `init.rs:763` (delete the fields).
  - `tests/block_on_baseline.txt` (lower the render_dialogs.rs count).
- Test: `src/window_egui/app_menu.rs` existing `new_palette_commands_are_handled` (:930-965). Add `"Database: Schema Compare"` to `NEW_COMMANDS`.

**Interfaces:**
- Consumes: Task 7 `open_schema_compare_tab`.

- [ ] **Step 1:** Add `"Database: Schema Compare"` to `NEW_COMMANDS`. Add the test `schema_diff_alias_opens_schema_compare`: `run_extra_command(&mut t, "Database: Schema Diff")` returns true and opens a tab whose `schema_compare_state.is_some()`.
- [ ] **Step 2:** `cargo test --lib app_menu` → FAIL.
- [ ] **Step 3:** Re-point the entries and delete the legacy code. Run `grep -rn "schema_diff\|SchemaDiff" src`; the only hits left are the alias arm and its test.
- [ ] **Step 4:** `cargo test --lib app_menu && cargo test --test no_block_on_in_ui` → PASS.
- [ ] **Step 5:** Commit `refactor(schema-compare): replace the legacy Schema Diff dialog`.

### Task 9: Documentation matches the code

**Files:**
- Modify: `README.md` (:92, :439, :505), `docs/DATA_TRANSFER.md` (new section "Schema Compare"), `docs/USER_GUIDE.md`, `docs/WHATS_NEW.md` (next `## <version>` section), `AGENTS.md` layout table (one row: `src/schema_compare/` headless + `window_egui/schema_compare_{ui,jobs}.rs`)
- Test: none new. The existing in-app docs tests (`in_app_docs`) must stay green.

- [ ] **Step 1:** Rewrite the three README lines. Example text for :92: "**Schema Compare**: tables, columns, primary keys, indexes, foreign keys, check constraints, views, routines and triggers, with a forward script and a rollback script (data in dropped columns is not restored; the rollback says so)". Document:
  - the dependency order;
  - the cross-engine `-- manual:` rule;
  - drops being off by default;
  - the Safety mode and type-to-confirm behaviour.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(schema-compare): document full schema compare and rollback`.

---

## Self-review notes

- Spec coverage: indexes, FK, constraints (check, PK), views, routines and triggers are covered (Tasks 1-3). The forward script is Task 4 and the rollback Task 5. The README is fixed in Task 9. The old dialog is replaced in Task 8. Unique constraints that are not indexes (PG `UNIQUE` constraint) appear as unique indexes, because PG backs them with an index. Task 2 must read them from `pg_index` (`indisunique`) so they are not lost.
- Out of scope, listed for follow-up: sequences, enums/user types, partitions, grants, and comments.
