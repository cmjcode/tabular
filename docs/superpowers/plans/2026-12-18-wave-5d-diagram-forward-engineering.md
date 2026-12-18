# Wave 5D: Forward Engineering (Design Tables in the Diagram, Generate DDL)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Design new tables and change existing ones (columns, types, primary key, nullability, foreign keys) on the diagram canvas, then generate the DDL that makes the database match the design. The script opens in a new SQL tab on the diagram's connection; running it is a normal editor run, so Safety mode and approvals apply. After the schema reloads, applied designs disappear by themselves.

**Architecture:**
- **Design overlay, not edited columns.** `merge_schema` (`src/diagram_schema.rs:285`) overwrites `columns` / `column_meta` of every table that exists in the database (:520-524) on each sync, and the diagram sync merge does not compare columns (`src/diagram_sync.rs:84`, "Kolom dan FK berasal dari skema live"). So the wanted state is stored separately: `DiagramNode::design: Option<TableDesign>`. Live columns stay the truth for drawing and relations; the design is the target.
  - New tables are `detached` nodes (the flag Mermaid import already uses, kept by `merge_schema` :454-460) with a design; their `columns`/`column_meta` mirror the design so they draw like any table.
  - Existing tables show a header badge "Design +a ~c −r" with a tooltip that lists the changes; the editor shows the full diff.
- **DDL comes from the existing schema-compare engine** (`src/data_transfer/compare_structure.rs`): design columns are the *source*, live columns the *target*: `diff_structure` (:142) → `structure_sync_statements` (:268); new tables use `data_transfer::types::create_table_sql` (types.rs:256). Foreign keys are not covered by that engine yet, so a small `fk_statement` lives in the new module.
- **Dependency on Wave 3 (schema compare complete):** `docs/superpowers/plans/2026-12-18-wave-3a-schema-compare.md` adds a pure `src/schema_compare/` engine: `SchemaModel` / `TableDef` / `FkDef`, `diff_schema`, `forward_script`, and `script_pair(source, target, ..) -> ScriptPair { up, down }` (rollback = reverse diff, with data-loss warnings). Tasks 1-8 use only today's column engine so 5D can ship before 3A; the FK generator and the missing rollback are the seams. **Task 9 (run only after 3A is merged)** converts the diagram to two `SchemaModel`s and switches `design_script` to `script_pair`, which brings FK/PK changes and the rollback script and deletes the interim FK code.
- Headless: `src/diagram_design.rs` (design operations), `src/diagram_forward.rs` (script). UI: `src/diagram_design_view.rs` (modal, same pattern as `src/diagram_relation_editor.rs`), small changes in `src/diagram_view.rs`, app handler in `src/window_egui/diagram.rs`.

**Tech Stack:** Rust 2024, eframe/egui, serde. Icons verified in egui_icons 0.0.1: `ICON_DESIGN_SERVICES`, `ICON_ADD_BOX`, `ICON_SCHEMA`, `ICON_KEY`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.5 item 4 ("Forward engineering: tabel rancangan di diagram → DDL, memakai mesin schema compare Gelombang 3"); gap §2.4 row 2.

**Depends on:** Wave 5A (commands, Diagram menu, undo: designs are inside `nodes`, so `DiagramDoc` covers them). `handle_diagram_action` may have gained `tab_idx` (split view); use it.

## Global Constraints

- Style helpers live in `crate::window_egui::style` (`tokens`, `Tone`, `tone_color`, `confirm_dialog` at style.rs:739/:765/:1411). Diagram view modules may import it, as `src/diagram_notes_view.rs:17` does; the headless modules named in this plan must not.
- Comments in Bahasa Indonesia; UI strings English; icons from `egui_icons::icons::ICON_*`; glyph test after adding icons.
- New UI uses `style::tokens` and `style::Tone`; the discard confirmation uses `style::confirm_dialog`.
- The app never executes generated DDL itself. It opens a SQL tab (`editor::create_new_tab_with_connection_and_database`, `src/editor.rs:157`); the user runs it through the normal path that applies `connection_safety::assess`.
- Identifiers through `schema_objects::sql::{quote_ident, quote_qualified}`; never format a raw name into SQL.
- New persistent fields: `#[serde(default, skip_serializing_if = …)]`; unknown-field tolerant (no `deny_unknown_fields`), so older clients that open a synced diagram ignore `design`. Do **not** add enum variants to persisted enums such as `RelationOrigin` (an old client would fail to parse the whole diagram).
- Subset tabs (`scoped_to.is_some()`) never generate DDL: add `GenerateDdl` to `modifies_source` in `handle_diagram_action` (`src/window_egui/diagram.rs:245-253`).
- Every user-facing action has a Diagram menu entry; clippy/fmt clean; no `block_on`.

## Review Focus

1. **A design survives schema reloads and sync merges.** Reloading the schema after designing a column on an existing table keeps the design; a teammate's sync merge with a different design shows a conflict instead of silently dropping one. Tests: `schema_merge_keeps_design`, `design_change_is_a_node_change` (Tasks 1 and 4).
2. **Applying the script clears exactly the applied designs.** After the database has the designed columns, the next `merge_schema` removes those designs; partially applied designs stay with the remaining diff. Test: `applied_design_is_cleared_partial_stays` (Task 4).
3. **New tables referencing each other are created in dependency order.** Parent first; a cycle between two new tables becomes CREATE + ALTER ADD CONSTRAINT (or a `-- manual:` line on SQLite) instead of a script that fails. Test: `new_tables_in_fk_order_and_cycles_split` (Task 3).
4. **Dropping a column is visible before it runs.** Removing a column in the design yields `DROP COLUMN`, and the script header lists destructive statements first as comments ("-- This script drops 1 column: orders.legacy"). Test: `drop_is_listed_in_header` (Task 3).
5. **Odd names are quoted for each engine.** Table `order items` and column `from` produce correctly quoted identifiers on PostgreSQL, MySQL, SQLite and SQL Server. Test: `identifiers_are_quoted_per_engine` (Task 3).

---

### Task 1: Design model on `DiagramNode`

**Files:**
- Modify: `src/models/structs.rs`: after `DiagramColumn` (:852):
  ```rust
  #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct DesignForeignKey { pub column: String, pub ref_table: String, pub ref_column: String }
  /// Struktur tabel yang diinginkan (forward engineering). Kolom live tetap di `column_meta`.
  #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct TableDesign {
      pub columns: Vec<DiagramColumn>,
      #[serde(default, skip_serializing_if = "Vec::is_empty")]
      pub foreign_keys: Vec<DesignForeignKey>,
  }
  ```
  and `DiagramNode` (:753) field `#[serde(default, skip_serializing_if = "Option::is_none")] pub design: Option<TableDesign>`; `Default` (:785); exhaustive literals (list in Wave 5C Task 4 / `cargo check`).
- Modify: `src/diagram_sync.rs` nodes compare list (:84): add `"design"`.
- Test: `src/diagram_sync.rs` tests, `src/diagram_storage.rs` tests (file round-trip pattern at :655)

- [ ] **Step 1: Write failing tests:** `design_round_trips_through_json`, `node_without_design_parses` (old JSON), `design_change_is_a_node_change` (`classify` reports a local change when only `design` differs), `three_way_merge_conflicts_on_both_sides_design`.
- [ ] **Step 2:** `cargo test --lib -- design_round_trips node_without_design design_change three_way_merge_conflicts_on_both` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): table design model`.

### Task 2: Design operations (headless)

**Files:**
- Create: `src/diagram_design.rs` (`pub mod diagram_design;` in `src/lib.rs`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, thiserror::Error, PartialEq, Eq)]
  pub enum DesignError {
      #[error("Enter a table name")] EmptyName,
      #[error("A table named {0} already exists in this diagram")] DuplicateTable(String),
      #[error("Column {0} appears twice")] DuplicateColumn(String),
      #[error("Add at least one column")] NoColumns,
      #[error("Column {0} has no type")] MissingType(String),
      #[error("{0} does not exist in this diagram")] UnknownReference(String),
      #[error("Tables from a linked database cannot be designed here")] Linked,
  }
  /// Tabel baru (detached) di `pos` dengan kolom id; kolom/column_meta dicerminkan dari design.
  pub fn new_table(state: &mut DiagramState, name: &str, pos: egui::Pos2, id_type: &str) -> Result<(), DesignError>;
  /// Mulai design dari kolom + FK live (bila belum ada).
  pub fn begin(node: &mut DiagramNode) -> Result<&mut TableDesign, DesignError>;
  /// Simpan design hasil editor (validasi semua aturan di atas; referensi FK harus tabel/kolom diagram atau kolom design tabel baru).
  pub fn set_design(state: &mut DiagramState, table: &str, design: TableDesign) -> Result<(), DesignError>;
  /// Buang design; tabel baru (detached + design) ikut dihapus beserta relasi virtualnya.
  pub fn discard(state: &mut DiagramState, table: &str);
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub enum ChangeKind { Added, Removed, Changed(Vec<crate::data_transfer::compare_structure::ColumnAttribute>) }
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct ColumnChange { pub column: String, pub kind: ChangeKind }
  /// Perbedaan design vs kolom live lewat `diff_structure` (opsi bawaan, `db` di kedua sisi).
  pub fn changes(node: &DiagramNode, db: &DatabaseType) -> Vec<ColumnChange>;
  /// Tipe kolom yang sudah dipakai di diagram, paling sering dulu (saran combo box; tanpa tahu engine).
  pub fn type_suggestions(state: &DiagramState) -> Vec<String>;
  /// Tipe PK yang paling sering di diagram, atau "integer".
  pub fn default_id_type(state: &DiagramState) -> String;
  pub fn has_designs(state: &DiagramState) -> bool;
  ```
- `changes` maps `ColumnDiffKind::OnlyInSource` → `Added`, `OnlyInTarget` → `Removed`, `Changed` → `Changed(attrs)`. With `src_db == dst_db`, `types_match` (compare_structure.rs:115) compares types case-insensitively, then by `parse_type` logical type, so the engine matters (`int4` vs `integer` on PostgreSQL). Callers pass `DiagramState::engine` (Task 6); when it is `None` they pass `DatabaseType::PostgreSQL` and the badge may over-report type changes, which the generated script (built with the real engine in Task 7) does not.
- [ ] **Step 1: Write failing tests:** `new_table_is_detached_with_id_column`, `new_table_rejects_duplicate_and_empty_name`, `begin_copies_live_columns_and_fks`, `set_design_validates_columns_and_references`, `set_design_mirrors_columns_for_new_tables`, `discard_removes_new_table_and_its_relations`, `discard_keeps_existing_table`, `changes_lists_added_removed_changed`, `linked_tables_cannot_be_designed`, `type_suggestions_by_frequency`.
- [ ] **Step 2:** `cargo test --lib diagram_design` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): design operations`.

### Task 3: DDL script from designs (headless)

**Files:**
- Modify: `src/data_transfer/types.rs`: `pub fn create_table_sql_with(src, dst, table_sql, columns, constraints: &[String]) -> String` (table-level definitions appended after `PRIMARY KEY`); `create_table_sql` (:256) delegates with `&[]` (output unchanged).
- Create: `src/diagram_forward.rs` (`pub mod diagram_forward;` in `src/lib.rs`)
- Test: `src/data_transfer/types.rs` tests, `src/diagram_forward.rs`

**Interfaces:**
- Produces:
  ```rust
  pub struct DesignScript {
      pub statements: Vec<String>,   // termasuk baris komentar `-- manual:` (lihat count_executable_statements)
      pub destructive: Vec<String>,  // "orders.legacy" untuk tiap DROP COLUMN
      pub warnings: Vec<String>,
  }
  pub fn design_script(state: &DiagramState, db: &DatabaseType) -> DesignScript;
  /// Teks skrip lengkap dengan header komentar (nama database, jumlah statement, daftar DROP).
  pub fn script_text(script: &DesignScript, db_name: &str) -> String;
  /// FK sebagai ALTER TABLE ... ADD CONSTRAINT. SQLite → baris `-- manual:`.
  /// SEAM Wave 3: ganti dengan generator FK/constraint dari compare_structure saat tersedia.
  pub fn fk_statement(db: &DatabaseType, child: &str, column: &str, parent: &str, ref_column: &str) -> String;
  ```
- Order: (1) new tables (detached + design) topologically by design FKs, parents first; FKs among new tables go inline via `create_table_sql_with` constraints `FOREIGN KEY (c) REFERENCES p (rc)`; when a cycle exists, the back edge becomes an `fk_statement` after all CREATEs. (2) existing tables with a design: `diff_structure(design_as_source, live_as_target, db, db, &StructureOptions::default())` then `structure_sync_statements(&result, db, db, &quote_qualified(db, table), StructureSyncParts { add_missing_columns: true, alter_changed_columns: true, drop_extra_columns: true, create_missing_tables: false })`. (3) design FKs of existing tables that are not in `node.foreign_keys` → `fk_statement`. Constraint name `fk_{child}_{column}` truncated to 63 chars (PostgreSQL limit), quoted.
- `DiagramColumn` → `SourceColumn { name, data_type: type_name, nullable, primary_key: is_pk }`.
- Rollback: **not generated here** (Wave 3 adds rollback scripts to `compare_structure`; when it lands, `script_text` appends it). Record this in the module doc comment.
- [ ] **Step 1: Write failing tests** (one fixture per engine: PostgreSQL, MySQL, SQLite, MsSQL):
  - `create_table_sql_with_appends_constraints` and existing `create_table_sql` tests unchanged.
  - `new_table_creates_with_primary_key`.
  - `added_column_on_existing_table_is_alter_add` (MsSQL uses `ADD` without `COLUMN`, matching compare_structure.rs:298-306).
  - `removed_column_is_drop_and_listed` / `drop_is_listed_in_header`.
  - `changed_type_on_sqlite_is_manual_comment`.
  - `new_tables_in_fk_order_and_cycles_split`.
  - `fk_on_existing_table_is_alter_add_constraint` and `fk_on_sqlite_existing_table_is_manual`.
  - `existing_fk_is_not_repeated`.
  - `identifiers_are_quoted_per_engine`.
  - `no_designs_gives_empty_script`.
- [ ] **Step 2:** `cargo test --lib -- diagram_forward create_table_sql_with` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib compare_structure types::` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): generate DDL from table designs`.

### Task 4: Designs and schema sync

**Files:**
- Modify: `src/diagram_design.rs`: `pub fn reconcile(state: &mut DiagramState, db: &DatabaseType) -> usize` — drop `design` of nodes that are no longer `detached`, whose `changes(..)` is empty and whose design FKs all exist in `foreign_keys`; returns how many were cleared. `merge_schema` (`src/diagram_schema.rs:285`) is not changed: it never touches `design`, and when a detached design table appears in the live schema it already sets `detached = false` (:522) and replaces the columns.
- Modify: `src/window_egui/diagram.rs` `apply_diagram_schema` (:1126): right after `merge_schema(..)` (:1171), when the engine is known, call `reconcile`; if it cleared any, toast `"{n} table design(s) now match the database"`.
- Test: `src/diagram_design.rs`, `src/diagram_schema.rs` tests (:700+)

- [ ] **Step 1: Write failing tests:** `schema_merge_keeps_design` (merge with live columns that differ → design still there), `applied_design_is_cleared_partial_stays`, `new_table_becomes_live_and_design_clears`.
- [ ] **Step 2:** `cargo test --lib -- schema_merge_keeps_design applied_design new_table_becomes_live` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): clear designs once the database matches`.

### Task 5: Design editor modal

**Files:**
- Create: `src/diagram_design_view.rs` (`pub mod diagram_design_view;` in `src/lib.rs`; pattern: `src/diagram_relation_editor.rs` `render_relation_editor(ctx, state)` called at diagram_view.rs:4333)
- Modify: `src/models/structs.rs` `DiagramState`: `#[serde(skip)] pub design_editor: Option<crate::diagram_design_view::DesignDraft>`
- Modify: `src/diagram_view.rs`: call `crate::diagram_design_view::render_design_editor(ui.ctx(), state)` next to the relation editor (:4333)
- Test: `src/diagram_design_view.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub struct DesignDraft {
      pub table: String,          // id node; editable hanya untuk tabel baru
      pub is_new: bool,
      pub pos: egui::Pos2,        // posisi tabel baru
      pub columns: Vec<DiagramColumn>,
      pub foreign_keys: Vec<DesignForeignKey>,
      pub error: Option<String>,
      pub confirm_discard: bool,
  }
  impl DesignDraft {
      pub fn for_new(state: &DiagramState, pos: egui::Pos2) -> Self;   // nama "new_table", kolom id default_id_type
      pub fn for_existing(state: &DiagramState, table: &str) -> Option<Self>; // dari design atau kolom live
  }
  /// Terapkan draft: new_table/set_design; error masuk ke draft.error dan modal tetap terbuka.
  pub fn commit(state: &mut DiagramState, draft: &mut DesignDraft) -> bool;
  pub fn render_design_editor(ctx: &egui::Context, state: &mut DiagramState);
  ```
- Modal layout (`egui::Modal`, English strings): title "Design table" / "New table"; name field (new only); a grid with Name, Type (text field + combo of `type_suggestions`), PK checkbox, Nullable checkbox, row buttons Move up / Move down / Remove (`ICON_ARROW_UPWARD`, `ICON_ARROW_DOWNWARD`, `ICON_DELETE` — check presence in `icons.rs`); "Add column"; Foreign keys section (column combo → table combo → column combo from diagram nodes); live diff summary from `changes` for existing tables; buttons "Save design" (commit → `save_requested`), "Discard design" (`style::confirm_dialog`), "Cancel".
- [ ] **Step 1: Write failing tests:** `for_new_starts_with_id_column`, `for_existing_copies_live_columns`, `commit_new_table_adds_detached_node`, `commit_error_keeps_modal_open`, `commit_requests_save`.
- [ ] **Step 2:** `cargo test --lib diagram_design_view` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; glyph test PASS.
- [ ] **Step 5:** Commit `feat(diagram): table design editor`.

### Task 6: Canvas entry points, badge and commands

**Files:**
- Modify: `src/models/structs.rs` `DiagramState`: `#[serde(skip)] pub engine: Option<crate::models::enums::DatabaseType>` (set by the app, Task 7)
- Modify: `src/diagram_view.rs`:
  - background context menu (:1173): "New Table…" (opens `DesignDraft::for_new` at the click position, same conversion as "Add Group" :1177-1180)
  - table context menu (:2322, non-linked branch after :2370): "Edit Design…"; when a design exists also "Discard Design…"
  - header badge for nodes with `design`: "Design" plus `+a ~c −r` counts in `style::Tone::Info` colour; tooltip lists `changes(node, engine)`; new tables show "New" instead
  - toolbar: "Design" `toolbar_square_button` (`ICON_DESIGN_SERVICES`) menu: "New Table…", "Generate DDL…" (disabled when `!has_designs`), "Discard All Designs…"
- Modify: `src/diagram_commands.rs`: `NewTable`, `EditDesign(String)`, `GenerateDdl` (→ `Applied::App(DiagramAction::GenerateDdl)`), `DiscardAllDesigns`
- Modify: `src/diagram_view.rs` `DiagramAction` (:67): `GenerateDdl`
- Modify: `src/window_egui/app_menu.rs`: Diagram menu "New Table…", "Generate DDL from Design…"
- Test: `src/diagram_commands.rs`, `src/window_egui/app_menu.rs`

- [ ] **Step 1: Write failing tests:** `new_table_command_opens_draft_at_view_centre`, `generate_ddl_without_designs_is_not_applicable` ("No table designs to generate"), `generate_ddl_command_returns_app_action`, `discard_all_designs_removes_new_tables`, keys in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib -- diagram_commands app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; glyph test PASS.
- [ ] **Step 5:** Commit `feat(diagram): design tables from the canvas`.

### Task 7: App handler — open the script in a SQL tab

**Files:**
- Modify: `src/window_egui/diagram.rs`:
  - `handle_diagram_action` (:235): add `DiagramAction::GenerateDdl` to `modifies_source` (:245-253); handler: engine = connection type of `conn_id` (same lookup as `multi_compare_ui::connection_type` :304; make a shared `pub(crate) fn connection_type(t: &Tabular, id: Option<i64>)` in `window_egui/diagram.rs` or reuse `schema_actions.rs:636` by making it `pub(crate)`); unknown engine or non-SQL engine (Redis, MongoDB) → `toasts.error("DDL generation needs a SQL connection")`; empty script → `toasts.info("No table designs to generate")`; else `crate::editor::create_new_tab_with_connection_and_database(self, format!("{db} design.sql"), script_text(..), Some(conn_id), Some(db))`.
  - `open_database_diagram` (~:740) and `apply_diagram_schema` (:1126): set `state.engine = connection type` so the canvas compares types with the right engine.
- Test: `src/window_egui/diagram.rs` tests (:1987 module)

- [ ] **Step 1: Write failing tests:** `generate_ddl_opens_sql_tab_on_diagram_connection` (`Tabular::new()`, push a PostgreSQL `ConnectionConfig` with id 1, diagram tab with a new design table → a new tab whose `connection_id == Some(1)` and content contains `CREATE TABLE`), `generate_ddl_refused_in_subset_tab`, `generate_ddl_on_redis_shows_error`.
- [ ] **Step 2:** `cargo test --lib -- generate_ddl_` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib diagram` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): open generated DDL in a SQL tab`.

### Task 8: Docs and ADR

**Files:**
- Create: `docs/adr/0016-diagram-table-design-overlay.md` (why a design overlay instead of editing live columns; why DDL opens in the editor instead of running; the Wave 3 seam for FK/index diff and rollback)
- Modify: `docs/USER_GUIDE.md` (designing tables, generating DDL), `docs/WHATS_NEW.md`, `AGENTS.md` layout table (one row: "Diagram forward engineering | `src/diagram_design.rs`, `src/diagram_forward.rs`, `src/diagram_design_view.rs` | design overlay on `DiagramNode::design`; DDL via compare_structure; opens in a SQL tab; ADR 0016"), roadmap §3.5 item 4 note.

- [ ] **Step 1:** Write.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(diagram): forward engineering`.

### Task 9 (after Wave 3A is merged): Switch to `schema_compare::script_pair`

**Files:**
- Modify: `src/diagram_forward.rs`, `src/window_egui/diagram.rs` (GenerateDdl handler), `docs/USER_GUIDE.md` and ADR 0016 (rollback script now generated)
- Test: `src/diagram_forward.rs`

**Interfaces:**
- Consumes: `schema_compare::{SchemaModel, TableDef, ColumnDef, FkDef, SchemaCompareOptions, ScriptOptions, script_pair, ScriptPair, MigrationScript::render}` (Wave 3A Tasks 1, 3-5).
- Produces:
  ```rust
  /// (source = tabel dengan design + tabel lain apa adanya, target = kolom/FK live). Tabel baru hanya ada di source.
  pub fn design_models(state: &DiagramState, db: &DatabaseType) -> (SchemaModel, SchemaModel);
  pub struct DesignScripts { pub up: String, pub down: String, pub warnings: Vec<String>, pub has_drops: bool }
  pub fn design_scripts(state: &DiagramState, db: &DatabaseType) -> DesignScripts;
  ```
  `ScriptOptions { include_drops: true, kinds: {Table, Column, PrimaryKey, ForeignKey} }` (indexes, views, routines and triggers are not modelled by the diagram, so they never appear as drops). Only tables that have a design go into the two models; tables without a design are identical on both sides and are left out, so nothing else can be dropped.
- `design_script`, `fk_statement` and `create_table_sql_with` callers in this module are removed (keep `create_table_sql_with` in `types.rs` if anything else uses it, else remove it too).
- The GenerateDdl handler opens two SQL tabs: `"{db} design.sql"` (up) and `"{db} design rollback.sql"` (down, header comment "Run this to undo the design script").

- [ ] **Step 1: Write failing tests:** port every Task 3 test to `design_scripts` (same assertions on `up`), plus `rollback_drops_new_table_and_restores_altered_column` and `rollback_warns_about_dropped_column_data`.
- [ ] **Step 2:** `cargo test --lib diagram_forward` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib schema_compare` → PASS.
- [ ] **Step 5:** Commit `refactor(diagram): generate design DDL and rollback with schema compare`.
