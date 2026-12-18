# Wave 7G: Test Data Generator (outline)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: outline.** Expand each task with `superpowers:writing-plans` before execution.

**Goal:** Fill one or more tables with realistic fake rows that respect column types, NOT NULL, unique keys and foreign keys, previewed as SQL before anything is written, for local and test databases.

**Architecture:** Headless `src/test_data/`:
- `plan.rs` builds a `GenPlan` from cached schema and orders tables topologically by FK. FKs come from `cache_data::read_foreign_keys_cache` (:840, headless). Columns: `cache_data::get_columns_from_cache` (:883) takes `&Tabular` and returns only `(name, type)`, so Task 1 adds a headless `read_columns_cache(pool, conn_id, db)` next to `read_foreign_keys_cache`, and nullability, defaults, identity/auto-increment and unique keys come from one read-only live metadata query per table in the plan job (`information_schema` / `PRAGMA table_info` / `sys.columns`), because `column_cache` does not hold them (cycles: nullable FK filled in a second `UPDATE` pass, otherwise refused with a message);
- `values.rs` generates values per column (type + name heuristics: `email`, `phone`, `name`, `first_name`, `city`, `url`, `*_at`/`*_date`, `price`/`amount`, `status` from an existing CHECK/enum when cached);
- `sql.rs` renders batched `INSERT`s per driver using `schema_objects::sql::{quote_ident, quote_qualified}` and bound parameters where the driver path supports it.

Execution goes through the normal query job path with `connection_safety::assess` on every statement and inside one transaction. UI: a dialog from the table context menu "Generate Test Data…" and Project > Test Data. Parent keys for FKs come either from rows generated in the same plan or from a read-only `SELECT key FROM parent LIMIT 1000` sample.

**Tech Stack:** `rand` 0.10 (direct dependency). Own small English word lists in `src/test_data/words.rs` (names, streets, cities, companies; ≈ 2 KB each). The `fake` crate is not added (see D1).

**Spec:** roadmap §4 row 7: "**Generator data uji** (isi tabel dengan data palsu sadar FK dan tipe) | Melengkapi integration test dan Blueprint | M".

## Decisions

- D1 No `fake` crate in v1: it is large, its locale data is mostly unused, and deterministic seeds matter more for tests. Open decision for the owner if richer data is wanted.
- D2 Refused on connections whose environment is Production (`connection_env::effective`, `src/connection_env.rs:111`) and on Read-only Safety mode; Confirm-all-writes shows the existing confirmation. Never available to MCP agents in v1.
- D3 Deterministic: a seed field (default random, shown) reproduces the same rows.
- D4 Row count cap 100 000 per table per run; batches of 500 rows; progress in the background tasks dock with Cancel (rolls back).

## Review Focus

1. Unique and primary keys never collide with existing rows (sample existing max for integer keys; UUID keys generated; unique text columns get a run-scoped suffix).
2. Self-referencing FK (`employees.manager_id`) and FK cycles are handled or refused with a clear explanation, never an FK violation halfway.
3. Column types per driver (Postgres `jsonb`, arrays, enums; MySQL `ENUM`/`SET`, `TINYINT(1)`; MsSQL `datetime2`, `uniqueidentifier`; SQLite affinity) produce valid literals.
4. Production connections are refused even when the user selected the table from a non-production tab.
5. Cancel mid-run leaves the database unchanged (single transaction; MsSQL and MySQL DDL-free path).

## Tasks (outline)

1. **Schema plan + topological order** (`plan.rs`): `pub fn build_plan(tables: &[TableSchema], targets: &[(String, usize)]) -> Result<GenPlan, PlanError>`; tests `orders_parents_first`, `self_reference_uses_second_pass`, `cycle_without_nullable_fk_is_refused`.
2. **Value generators** (`values.rs`): `pub fn generator_for(col: &ColumnSchema, db: &DatabaseType) -> Gen`; seeded `rand::rngs::StdRng`; tests per type family and name heuristic, `same_seed_same_rows`.
3. **SQL rendering** (`sql.rs`): `pub fn insert_batches(db, table, cols, rows, batch) -> Vec<String>`; tests per driver for quoting and literals, MsSQL 1000-row VALUES limit respected.
4. **Key sampling and uniqueness**: read-only sampler via `agent::bound_query` style parameterized SELECT; tests with in-memory SQLite.
5. **Runner**: transaction, `assess` per statement, progress events, cancel → rollback; in-memory SQLite integration test `run_inserts_and_rolls_back_on_cancel`.
6. **Dialog UI**: table list with counts, per-column generator override (dropdown), seed, SQL preview (first 20 statements), Run; entry from the table context menu (`src/window_egui/schema_menus.rs`) and Project menu.
7. **Docs and menu/palette entries** (`"Database: Generate Test Data"`), `AGENTS.md` row.

## Left for later

Generate from the Blueprint diagram's designed (not yet created) tables; data sets saved per integration-test suite as setup steps; AI-suggested generators from column comments.
