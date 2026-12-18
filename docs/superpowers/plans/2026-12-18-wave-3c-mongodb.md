# Wave 3C: Real MongoDB (queries from the editor, document editor, safe writes)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A MongoDB tab runs `find`, `aggregate`, `count` and `distinct` from the editor. Queries use the same JSON format as Multi-compare. Results show as a flattened grid. A document can be inserted, edited (Extended JSON) or deleted. Every write passes `connection_safety::assess`.

**Architecture:**
- **Command model.** The JSON query format in `data_transfer::mongo_source` (`MongoQuery`, `parse_mongo_query` :49) grows into a `MongoCommand` enum with an `"op"` field. `parse_mongo_query` stays the read-only subset that Multi-compare uses.
- **Classification.** A Mongo-aware classifier (`agent::classify::classify_mongo_command`) replaces today's blanket `Unknown` (classify.rs:521). Read-only connections can then run reads, and writes are confirmed or blocked like SQL.
- **Execution.** `execute_mongodb_query_job` (execute.rs:2749) stops returning the "not supported" info row and dispatches the command.
- **Row identity.** Each result row carries its `_id` as canonical Extended JSON in a new `row_keys` field, so the document editor targets the exact document even when `_id` is not an ObjectId.

**Tech Stack:** Rust 2024, `mongodb` 3.9.1, `bson` 3 (`uuid-1`), egui 0.36.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 1 ("MongoDB sungguhan: eksekusi find/aggregate/count/distinct dari editor (JSON query, sama dengan format Multi-compare di mongo_source.rs), editor dokumen Extended JSON, tulis lewat connection_safety::assess"). Gap §2.1 row 1 (`src/connection/execute.rs:2757`).

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings and docs are in English. Icons come from `ICON_*`. Spacing and colour come from `style::tokens` and `style::Tone`.
- Every Mongo write (insert, update, replace, delete, and an aggregate with `$out`/`$merge`) goes through `connection_safety::assess`. In the editor that means `editor::execute_query_with_safety` (editor.rs:10318). In the document editor it means an explicit `assess` call before the job starts.
- Delete or update with an empty filter `{}` asks for confirmation in every Safety mode except Read-only, which blocks it. This is the Mongo equivalent of "UPDATE without WHERE".
- No DB call from a render path: use `spawn_then` / `QueryJob`. No new `block_on`.
- The Multi-compare JSON format stays backward compatible. Every existing `mongo_source` test still passes, and `parse_mongo_query` still rejects write ops.
- `ConnectionConfig` never leaves the process. `QueryResultMessage.row_keys` holds `_id` values only, no other document content beyond what the grid already shows.
- Each new feature gets a menu entry plus palette command (`app_menu.rs` `MENUS`, `run_extra_command` :661).
- Every new or changed `DiagCode` keeps its `explain.rs` entry and its `### <ID>` heading in `docs/QUERY_DIAGNOSTICS.md` (tested).
- clippy `-D warnings`, rustfmt per file, `cargo test` green.

## Current state (verified on `wave-0`)

- `execute_mongodb_query_job(_options, pool)` at execute.rs:2749-2771 returns `Ok` with headers `["Info"]` and the text "MongoDB query execution is not supported…". Dispatch happens at execute.rs:837.
- `mongo_source.rs`:
  - `MongoQuery { collection, filter, projection, sort, pipeline, limit }` :18.
  - `parse_mongo_query` :49. Unknown fields are rejected; there is no `skip` and no `database`.
  - `cell_text` :106 and `flatten_documents` :137 return `TableData` with `NULL_MARKER`.
  - `fetch(client, database, query, row_limit, cancel)` :163 reads one extra document to detect truncation and checks `cancel` every 1000 documents.
  - Its only caller is `multi_compare.rs:682-696`.
- `DatabasePool::MongoDB(Arc<MongoClient>)` is at models/enums.rs:446. The database comes from `QueryExecutionOptions.selected_database` (types.rs:36; filled at execute.rs:524 from the tab's `database_name`, structs.rs:1976).
- The classifier turns Mongo into one `Unknown` statement (classify.rs:521). As a result Read-only blocks even reads, and Confirm-writes confirms every query.
- No document writes exist (no `insert_one`/`update_one`/`replace_one`/`delete_one` anywhere in `src`).
- Opening a collection (sidebar_tree.rs:1236-1252) creates a tab and calls `start_mongo_sample` (mongo_sample_jobs.rs:10). That shows one `_json` column per document, limit 100.
- Diagnostics: `query_diagnostics/mongo.rs::check` (:352) and `explain.rs` MDB5001-5004 (:270-302). MDB5002 already mentions `skip`, which the parser does not support.

## JSON command format (decided here)

```json
{"collection": "orders", "filter": {"status": "open"}, "projection": {"_id": 1, "total": 1}, "sort": {"created": -1}, "skip": 0, "limit": 50}
{"collection": "orders", "pipeline": [{"$group": {"_id": "$status", "n": {"$sum": 1}}}]}
{"op": "count",      "collection": "orders", "filter": {"status": "open"}}
{"op": "distinct",   "collection": "orders", "key": "status", "filter": {}}
{"op": "insertOne",  "collection": "orders", "document": {"total": 10}}
{"op": "insertMany", "collection": "orders", "documents": [{...}, {...}]}
{"op": "updateOne",  "collection": "orders", "filter": {"_id": {"$oid": "..."}}, "update": {"$set": {"total": 12}}, "upsert": false}
{"op": "updateMany", "collection": "orders", "filter": {...}, "update": {...}}
{"op": "replaceOne", "collection": "orders", "filter": {"_id": ...}, "replacement": {...}}
{"op": "deleteOne",  "collection": "orders", "filter": {...}}
{"op": "deleteMany", "collection": "orders", "filter": {...}}
```

- `op` defaults to `find`, or to `aggregate` when `pipeline` is present.
- `skip` is only valid for `find`.
- An `"op"` key is also accepted by `parse_mongo_query`, but only when it is `find` or `aggregate`.

## Review Focus

1. **`deleteMany` with `{}` on Production (Confirm-writes) or Standard.** It must ask, with the reason "Deletes every document in orders". On Read-only it is blocked. Tests: `empty_filter_delete_needs_confirmation`, `read_only_blocks_mongo_writes_but_allows_find` (Task 2).
2. **Aggregate with `$out` or `$merge` is a write.** It must not slip through as a read on a Read-only connection. Test: `aggregate_with_out_is_write` (Task 2).
3. **Editing a document whose `_id` is a string, number or UUID** (not ObjectId). The save must target exactly that `_id` (canonical Extended JSON round trip). The grid shows the hex/relaxed text, but the filter uses `row_keys`. Test: `row_keys_round_trip_non_objectid_ids` (Task 3), `replace_targets_row_key` (Task 5).
4. **A tab with no database selected.** The query fails with "Select a database for this MongoDB tab". It must not use `admin`, and it must not fail with a driver error. Test: `mongo_job_without_database_errors_clearly` (Task 3).
5. **Huge collections.** `find` without `limit` stops at `max_rows` (setting `max_result_rows`, default 50 000), shows the "Result truncated" toast, and Stop cancels within about 1000 documents. Test: `find_without_limit_uses_max_rows` (Task 3).

---

### Task 1: `MongoCommand` parser

**Files:**
- Modify: `src/data_transfer/mongo_source.rs` (keep `MongoQuery` and `parse_mongo_query`; add the command model next to them)
- Test: inline (next to existing tests)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub enum MongoCommand {
      Find { query: MongoQuery, skip: Option<u64> },
      Aggregate { query: MongoQuery },              // query.pipeline is Some
      Count { collection: String, filter: Document },
      Distinct { collection: String, key: String, filter: Document },
      InsertOne { collection: String, document: Document },
      InsertMany { collection: String, documents: Vec<Document> },
      Update { collection: String, filter: Document, update: UpdateSpec, many: bool, upsert: bool },
      Replace { collection: String, filter: Document, replacement: Document, upsert: bool },
      Delete { collection: String, filter: Document, many: bool },
  }
  #[derive(Clone, Debug, PartialEq)]
  pub enum UpdateSpec { Document(Document), Pipeline(Vec<Document>) }
  impl MongoCommand {
      pub fn collection(&self) -> &str;
      pub fn is_write(&self) -> bool;        // Aggregate counts as write when a stage key is $out or $merge
      pub fn has_empty_filter(&self) -> bool; // Update/Delete with {} filter
      pub fn op_name(&self) -> &'static str;  // "find", "deleteMany", …
  }
  pub fn parse_mongo_command(text: &str) -> Result<MongoCommand, String>;
  ```
- `parse_mongo_query` accepts `op` only when it is `"find"` or `"aggregate"`, and still rejects every write op with the error `"Only find and aggregate are allowed here"`.
- Validation:
  - `update` must be an object whose keys all start with `$`, or an array (a pipeline).
  - `replacement` must not contain `$` keys at the top level.
  - Error messages name the field, for example `"update must use operators like $set"`.

- [ ] **Step 1: Write failing tests:**
  - `find_with_skip_parses`.
  - `op_defaults_to_aggregate_with_pipeline`.
  - `count_and_distinct_parse`.
  - `distinct_requires_key`.
  - `update_requires_operators`.
  - `replacement_rejects_operators`.
  - `insert_many_requires_array`.
  - `extended_json_ids_parse`: `{"$oid":"..."}`, `{"$numberLong":"5"}`, `{"$uuid":"..."}` in a filter.
  - `parse_mongo_query_still_rejects_writes`.
  - `aggregate_with_out_is_write_command`.
- [ ] **Step 2:** `cargo test --lib mongo_source` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test --lib mongo_source multi_compare` → PASS.
- [ ] **Step 5:** Commit `feat(mongo): command model for find, aggregate, count, distinct and writes`.

### Task 2: Classify Mongo commands for Safety mode

**Files:**
- Modify: `src/agent/classify.rs` (Mongo arm at :521), `src/connection_safety.rs` (`assess` :125: a Mongo empty-filter rule next to the SQL no-WHERE check, which today skips Redis/Mongo at :146-147)
- Test: inline in both files

**Interfaces:**
- Consumes: Task 1 `parse_mongo_command`.
- Produces:
  - `pub fn classify_mongo_command(text: &str) -> StatementKind`:
    - Read: find, count, distinct, and aggregate without `$out`/`$merge`.
    - Write: insert, update, replace, delete, and aggregate with `$out`/`$merge`.
    - Unknown: text that does not parse.
  - `classify_query` for `DatabaseType::MongoDB` returns one `(text, classify_mongo_command(text))`. `ApiHttp` keeps `Unknown`.
  - In `assess`, a Mongo command with `has_empty_filter()` returns `Verdict::Confirm { title: "Write to every document", reason: format!("{} on {} has an empty filter and affects every document", op_name, collection) }`, unless the verdict is already Block.

- [ ] **Step 1: Write failing tests:**
  - `mongo_find_is_read`;
  - `mongo_writes_are_write`;
  - `aggregate_with_out_is_write`;
  - `invalid_mongo_text_is_unknown`;
  - `read_only_blocks_mongo_writes_but_allows_find` (assess with `SafetyMode::ReadOnly`);
  - `empty_filter_delete_needs_confirmation` (Standard mode → `Confirm`);
  - `filtered_delete_in_standard_is_allowed`.
- [ ] **Step 2:** `cargo test --lib classify connection_safety` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. The `agent::` tests still pass (`cargo test --lib agent::`), because MCP `run_query` on Mongo now classifies reads as Read.
- [ ] **Step 5:** Commit `feat(mongo): classify commands so Safety mode applies`.

### Task 3: Execute commands from the editor

**Files:**
- Modify:
  - `src/connection/execute.rs`: replace the body of `execute_mongodb_query_job` (:2749).
  - `src/connection/types.rs`: `QueryJobOutput` (:133) and `QueryResultMessage` (:106) gain `pub row_keys: Option<Vec<String>>` (`#[serde(default)]` where serialized); set it at the conversion at execute.rs:849-905.
  - `src/data_transfer/mongo_source.rs`: add `pub async fn run_command(...)` next to `fetch`.
  - `src/models/structs.rs`: `QueryTab.mongo_row_keys: Option<Vec<String>>`, stored when a result is applied (`editor::process_query_result`, editor.rs:10833) and cleared on a new query.
- Test: inline in mongo_source.rs (pure parts), env-gated live test in `src/connection/live_db_tests.rs` (`TABULAR_TEST_MONGO_URL`)

**Interfaces:**
- Consumes: Task 1.
- Produces:
  ```rust
  pub struct CommandOutput { pub table: TableData, pub row_keys: Option<Vec<String>> /* canonical EJSON of _id per row */, pub truncated: bool, pub affected: Option<u64> }
  pub async fn run_command(client: &mongodb::Client, database: &str, cmd: &MongoCommand, max_rows: u64, cancel: &AtomicBool) -> Result<CommandOutput, String>;
  pub fn id_key(doc: &Document) -> Option<String>; // canonical extended JSON of doc.get("_id")
  pub fn parse_id_key(key: &str) -> Result<Bson, String>;
  ```
- Output per op:
  - Find/Aggregate: reuse `fetch`; `skip` is added through `FindOptions`.
  - Count: `count_documents`, one column `count`.
  - Distinct: column `value`, one row per value via `cell_text`.
  - Writes: headers `["Result"]`, rows like `["Inserted 1 document"]`, and `affected_rows` set. `insertOne` also gives `["Inserted id", <relaxed EJSON>]`.
- `execute_mongodb_query_job`:
  - database = `options.selected_database` or `options.connection.database`, non-empty. Otherwise `Err(QueryExecutionError::Message("Select a database for this MongoDB tab"))`.
  - Parse errors become `QueryExecutionError::Message(<parser error>)`.
  - `max_rows = options.max_rows`.
  - Cancellation: an `AtomicBool` owned by the job, set when the tokio task is aborted. Use a drop guard like `SqliteStatementGuard` (execute.rs:280).
  - Timeouts: `options.query_timeout` via `tokio::time::timeout` → `QueryExecutionError::Timeout`.

- [ ] **Step 1: Write failing tests:**
  - `row_keys_round_trip_non_objectid_ids`: `id_key` then `parse_id_key` gives back the same `Bson` for ObjectId, String, Int64, Uuid binary, and a sub-document.
  - `mongo_job_without_database_errors_clearly`: call `execute_mongodb_query_job` with a `DatabasePool::MongoDB` built from `mongodb::Client::with_uri_str("mongodb://127.0.0.1:1")` (lazy, never connects) and empty database fields → `Err` with that message.
  - Live, gated:
    - `mongo_find_count_distinct_and_writes` (insertMany → count → distinct → updateOne → deleteMany with filter);
    - `find_without_limit_uses_max_rows` (insert 120 docs, `max_rows = 100` → 100 rows, `truncated`).
- [ ] **Step 2:** `cargo test --lib mongo_source execute::tests::mongo` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS (and the live tests pass with `TABULAR_TEST_MONGO_URL=mongodb://127.0.0.1:27017`).
- [ ] **Step 5:** Commit `feat(mongo): run commands from the editor`.

### Task 4: Editor experience (templates, diagnostics, menu)

**Files:**
- Modify:
  - `src/window_egui/sidebar_tree.rs:1236-1252`: opening a collection still shows the sample grid. The tab text becomes the template `{"collection": "<name>", "filter": {}, "limit": 100}` instead of an empty string, so Run gives the same view.
  - `src/query_diagnostics/mongo.rs`: know the `op`, `skip`, `key`, `document(s)`, `update`, `replacement` and `upsert` fields. `InvalidQuery` now comes from `parse_mongo_command`.
  - `src/query_diagnostics/explain.rs` (MDB5002 text :270-302 matches the parser).
  - `docs/QUERY_DIAGNOSTICS.md`.
  - `src/window_egui/app_menu.rs`: Database menu `Item("New MongoDB Query", "Database: New MongoDB Query", None)`, which opens a tab on the selected Mongo connection/database with the find template, or shows the toast "Select a MongoDB database in the sidebar first".
- Test: inline in query_diagnostics/mongo.rs; `NEW_COMMANDS` in app_menu.rs

**Interfaces:**
- Consumes: Task 1 parser.
- Produces: `pub(crate) fn mongo_query_template(collection: &str) -> String` in `window_egui/mongo_sample_jobs.rs`.

- [ ] **Step 1: Write failing tests:** `diagnostics_accept_write_ops` (no MDB5004 for a valid `deleteOne`), `diagnostics_flag_update_without_operators`, `template_parses` (`parse_mongo_command(&mongo_query_template("orders")).is_ok()`), and the menu command in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib query_diagnostics::mongo app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --lib explain` (doc-heading coverage test) → PASS.
- [ ] **Step 5:** Commit `feat(mongo): query template, diagnostics and menu entry`.

### Task 5: Document editor (insert, edit, delete)

**Files:**
- Create: `src/window_egui/mongo_document_editor.rs` (window + jobs), `src/data_transfer/mongo_edit.rs` (headless builders)
- Modify:
  - `src/data_table/render_data.rs`: the cell context menu (:1468) gets "Edit Document…", "Duplicate Document…" and "Delete Document…" when the active tab is a Mongo tab and `mongo_row_keys` has that row.
  - The background context menu (:1731) gets "Insert Document…".
  - `src/window_egui/mod.rs`: `Tabular.mongo_doc_editor: Option<MongoDocEditor>`.
- Test: inline in mongo_edit.rs

**Interfaces:**
- Consumes: Task 1 `MongoCommand`, Task 2 classifier and `assess`, Task 3 `parse_id_key`, `run_command`.
- Produces:
  ```rust
  // mongo_edit.rs (headless)
  pub enum EjsonMode { Relaxed, Canonical }
  pub fn document_to_ejson(doc: &Document, mode: EjsonMode) -> String; // pretty, 2-space
  pub fn ejson_to_document(text: &str) -> Result<Document, String>;    // error names line/column from serde_json
  pub fn replace_command(collection: &str, row_key: &str, edited: Document) -> Result<MongoCommand, String>; // filter {_id: parse_id_key}; refuses when edited _id differs ("Changing _id is not allowed; duplicate the document instead")
  pub fn delete_command(collection: &str, row_key: &str) -> Result<MongoCommand, String>;
  pub fn insert_command(collection: &str, doc: Document) -> MongoCommand;
  pub fn command_text(cmd: &MongoCommand) -> String; // canonical JSON text, the same thing assess sees
  // window
  pub(crate) struct MongoDocEditor { pub tab_id: usize, pub connection_id: i64, pub database: String, pub collection: String,
      pub row_key: Option<String>, pub text: String, pub mode: EjsonMode, pub error: Option<String>, pub saving: bool }
  ```
- Flow:
  1. **Edit** loads the full document by `_id` in `spawn_then`. The grid shows flattened, possibly truncated cells, so it never edits from grid text.
  2. The user edits the text; it is validated on every change with `ejson_to_document`.
  3. **Save:** `assess(&MongoDB, &command_text(cmd), mode)`. Block → error. Confirm → `style::confirm_dialog`. Allow → run.
  4. On success: toast, then re-run the tab's query by tab id.
- Delete uses `style::confirm_dialog` ("Delete document <id>?"), then `assess`. The collection name comes from the tab's last command (`parse_mongo_command(tab.content).collection()`), and the editor is disabled for aggregate results (their rows are not documents of one collection).

- [ ] **Step 1: Write failing tests:**
  - `ejson_round_trip_keeps_types` (dates, `NumberLong`, decimal128, binary).
  - `replace_targets_row_key` (string `_id` `"abc"` → filter `{"_id": "abc"}`).
  - `changing_id_is_refused`.
  - `delete_command_is_single`.
  - `command_text_is_classified_as_write`.
  - `ejson_error_mentions_line`.
- [ ] **Step 2:** `cargo test --lib mongo_edit` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Then `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui` → PASS.
- [ ] **Step 5:** Manual check against a local MongoDB:
  - Edit a document with a string `_id` and save. Re-running the query shows the change.
  - Delete asks first.
  - On a Read-only connection, Save is blocked with the Safety-mode reason.
- [ ] **Step 6:** Commit `feat(mongo): Extended JSON document editor`.

### Task 6: Docs

**Files:**
- Modify: `docs/USER_GUIDE.md` (section "MongoDB queries": command format table, Safety behaviour, document editor), `docs/DATA_TRANSFER.md` (Multi-compare: `op` accepted, read-only), `docs/WHATS_NEW.md`, `docs/MCP.md` (Mongo reads are now Read for agent access levels).

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(mongo): editor queries and document editor`.

---

## Self-review notes

- Spec coverage:
  - find/aggregate/count/distinct from the editor: Tasks 1 and 3.
  - Same format as Multi-compare: Task 1. It is a superset, and `parse_mongo_query` stays the read-only subset.
  - Extended JSON document editor: Task 5.
  - Writes through `assess`: Tasks 2, 3 (editor path) and 5.
- Not in scope:
  - a `mongosh`-style JavaScript shell (needs a JS engine; the same open decision as Wave 2 scripting);
  - index management and schema validation editing (follow-up).
