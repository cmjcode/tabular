# Wave 3I: New Engines as Plugins: Plugin-Path Gaps and the First Engine (Elasticsearch / OpenSearch)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:**
- Close the gaps in the engine-plugin path that a real non-ClickHouse engine hits:
  - Safety classification for console-style requests;
  - safe plugin icons;
  - JSON response tables.
- Ship the first new engine plugin: **Elasticsearch / OpenSearch**. It supports SQL (`_sql`) and Kibana-console requests (`GET /index/_search { … }`).
- List the remaining engines (Oracle, Cassandra, BigQuery, Snowflake) as follow-up plans, each with its decided plugin kind.

**Architecture:** Engine plugins already exist (ADR 0002):
- `src/driver_api/` defines the `EngineDriver`/`EngineSession` traits;
- the Wasm ABI `tabular-driver-v1` is in `wasm_host.rs`; its host imports are `log`, `http`, `take` and `now_ms`;
- the sidecar JSON-RPC host is `sidecar.rs`;
- manifests are in `manifest.rs`, under `<data_dir>/plugins/drivers/<id>/`;
- `DatabaseType::Plugin(String)`;
- the SDK is `plugins/sdk` (`trait Driver`, `export_driver!`);
- the example is `plugins/examples/clickhouse`.

The Wasm host gives plugins **HTTP only** (no TCP). This plan therefore picks Elasticsearch as the first engine: it is HTTP/JSON, so it fits Wasm with no native dependencies. Oracle needs a native sidecar (OCI/Instant Client or a TNS implementation); see the open decision in the coordinator report.

The host-side change is small: a declarative `http_console` capability lets `agent::classify` classify `GET|POST|PUT|DELETE /path` lines without running plugin code. Before this change, a non-SQL plugin is fail-closed `Unknown` (classify.rs:524-529), which blocks every query on a Read-only connection.

**Tech Stack:** Rust 2024; `wasmi` 2.0 host; plugin crate built for `wasm32-unknown-unknown` with `plugins/sdk` (serde, serde_json); Elasticsearch 7.10+/8.x `_sql` API; OpenSearch `_plugins/_sql`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 10 ("Engine baru sebagai plugin, urut permintaan: Oracle, Elasticsearch, Cassandra, BigQuery, Snowflake"), Global Constraint "Engine database baru masuk sebagai plugin (ADR 0002); enam engine lama tetap builtin". Gap §2.1 last row (`plugins/examples/` only has ClickHouse and DuckDB). See `docs/PLUGIN_DEVELOPMENT.md` :111-124 (Elasticsearch, Trino and BigQuery under wasm; Oracle, Cassandra and Kafka under sidecar).

## Global Constraints

- Comments are in Bahasa Indonesia; UI strings and docs are in English.
- Engine icons in the UI are `egui_icons::icons::ICON_*`. A manifest `icon` that is an emoji or other non-icon glyph is not rendered raw (Task 2).
- New engines are plugins. No builtin `DatabaseType` variant, no changes to the 6 builtin drivers (ADR 0002).
- Plugins never see `ConnectionConfig`. They get `ConnectParams` (its Debug output hides secrets). Secret options use `OptionKind::Secret` (stored in the secret store, driver_api/mod.rs:128).
- HTTP from a Wasm plugin goes only to hosts allowed by `permissions.http_hosts` (`HttpPolicy`, `driver_api/http.rs`).
- Every query from the editor on a plugin connection passes `connection_safety::assess`. Classification is host-side and declarative; plugin code never decides its own safety verdict.
- The ES plugin is an example and test fixture in `plugins/examples/elasticsearch`. It is not linked into the main crate (same as ClickHouse).
- clippy `-D warnings`, rustfmt per file, and `cargo test` must be green for the main crate. The plugin crate has its own `cargo test` (native target) and `build.sh` (wasm), like `plugins/examples/clickhouse/build.sh`.

## Current state (verified on `wave-0`)

- **Classification:** `agent::classify::classify_query` (classify.rs:512). For a `Plugin(id)` whose `driver_api::query::capabilities(id).query_language != Sql`, it gives one `Unknown` statement (:524-529). SQL plugins are split and classified like SQL.
- **Capabilities:** `EngineCapabilities { databases, schemas, query_language: QueryLanguage (Sql|Json|Text, :54), sql_dialect, cancel, ssh_tunnel, tls, preview_template }` (driver_api/mod.rs:65).
- **Execute:** `execute.rs:1970` checks `plugin_pool.capabilities.query_language == Sql`. Plugins answer `ExecuteReply::Output` or `ExecuteReply::HttpTable(HttpTableRequest)` (sdk lib.rs:120). The host parses `TableFormat::{JsonCompact, TsvWithNames, CsvWithNames, Ndjson}` (driver_api/http.rs:43, :217).
- **Icons:** `plugin_connection_form.rs:113-117` and `plugin_runtime/drivers_ui.rs:118-123` render `descriptor.icon` raw, or fall back to `ICON_EXTENSION`. The ClickHouse manifest uses `"icon": "🟨"`, an emoji that breaks the glyph rule.
- **Example:** `plugins/examples/clickhouse/` (`manifest.json`, `src/lib.rs`: `execute` :182 returns an `http_table`; native test `execute_defers_to_host_table_parsing` :246).

## Review Focus

1. **A Read-only Elasticsearch connection.**
   - Allowed: `GET /orders/_search {…}`, `POST /orders/_search {…}`, `POST /_sql {…}` and `SELECT … FROM orders`.
   - Blocked: `DELETE /orders`, `POST /orders/_doc {…}` and `POST /orders/_delete_by_query`.

   Test: `es_console_classification` (Task 1).
2. **A console request to a host other than the connection's.** For example, `GET http://evil.example/…`, or a path that tries `//evil.example`. The plugin only ever builds URLs from the connection host plus a path that must start with `/`, and the host policy rejects anything else. Test: `console_path_must_be_relative` (Task 4).
3. **`_sql` results larger than one page** (cursor pagination). Rows keep coming up to `max_rows`, then the cursor is closed (`POST /_sql/close`) so no scroll context leaks. Test: `sql_cursor_pages_and_closes` (Task 4).
4. **API key vs basic auth.** When the `api_key` secret option is set, the plugin sends `Authorization: ApiKey …` and no basic auth. The key never appears in logs or in error messages. Test: `api_key_header_and_redaction` (Task 3).
5. **A manifest with an emoji or unknown icon.** The UI shows `ICON_EXTENSION`, not a tofu box. A manifest icon given as an icon name (`"search"`) maps to the matching `ICON_*`. Test: `plugin_icon_resolves_names_and_rejects_glyphs` (Task 2).

---

### Task 1: Declarative HTTP-console classification for plugins

**Files:**
- Modify: `src/driver_api/mod.rs` (`EngineCapabilities` :65 gains `#[serde(default)] pub http_console: Option<HttpConsoleSpec>`), `src/agent/classify.rs` (Plugin arm :524), `docs/PLUGIN_DEVELOPMENT.md` (manifest reference)
- Test: inline in classify.rs (`plugin_tests` module :549)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
  pub struct HttpConsoleSpec {
      /// Akhiran path POST yang hanya membaca, mis. "/_search", "/_count", "/_msearch", "/_mget", "/_sql", "/_field_caps", "/_validate/query", "/_explain".
      pub read_post_suffixes: Vec<String>,
  }
  pub fn classify_console_request(spec: &HttpConsoleSpec, line: &str) -> StatementKind; // classify.rs
  ```
- Rules:
  - The text is split into requests: a line starting with `GET|HEAD|POST|PUT|PATCH|DELETE ` begins a request, and the following lines are its JSON body.
  - `GET`/`HEAD` → Read.
  - `POST` whose path (before `?`) ends with a listed suffix → Read.
  - Any other request → Write, except `DELETE` of a whole index (one path segment, no `_doc`) → `StatementKind::Ddl`, so Confirm-writes treats it like a DROP.
  - Lines outside requests are classified as SQL when `query_language == Sql`; otherwise they are Unknown.
  - Plugins with `http_console: None` behave as today.

- [ ] **Step 1: Write failing tests:**
  - `es_console_classification` (the request list from Review Focus 1, with a spec that lists `/_search` and `/_sql`);
  - `console_and_sql_mix_splits_requests`;
  - `plugin_without_console_spec_is_unchanged`;
  - `delete_index_is_ddl`.

  Register a test descriptor through `driver_api::registry` the same way existing driver_api tests do, or call `classify_console_request` directly for the pure cases.
- [ ] **Step 2:** `cargo test --lib classify` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --lib driver_api` → PASS (serde default keeps old manifests valid).
- [ ] **Step 5:** Commit `feat(plugins): declarative console classification for HTTP engines`.

### Task 2: Safe plugin icons

**Files:**
- Create: `src/driver_api/icon.rs`
- Modify: `src/window_egui/plugin_connection_form.rs:113-117`, `src/plugin_runtime/drivers_ui.rs:118-123`, `plugins/examples/clickhouse/manifest.json` (`"icon": "database"`), `docs/PLUGIN_DEVELOPMENT.md` (the icon field takes a name from the documented list)
- Test: inline

**Interfaces:**
- Produces: `pub fn resolve_icon(name: Option<&str>) -> &'static str`. It maps a small allowlist of names (`database`, `search`, `storage`, `cloud`, `table`, `analytics`, `bolt`, `hub`) to `egui_icons::icons::ICON_*.codepoint`. Anything else, including emoji, gives `ICON_EXTENSION.codepoint`. Verify every mapped icon exists in egui_icons 0.0.1 before listing it.

- [ ] **Step 1: Write the failing test** `plugin_icon_resolves_names_and_rejects_glyphs` (`"search"` → `ICON_SEARCH`; `"🟨"` → `ICON_EXTENSION`; `None` → `ICON_EXTENSION`).
- [ ] **Step 2:** `cargo test --lib driver_api::icon` → FAIL.
- [ ] **Step 3:** Implement and switch both render sites.
- [ ] **Step 4:** → PASS. `cargo test --test ui_glyph_coverage` → PASS.
- [ ] **Step 5:** Commit `fix(plugins): engine icons come from the icon font`.

### Task 3: Elasticsearch plugin: scaffold, connect, metadata

**Files:**
- Create: `plugins/examples/elasticsearch/{Cargo.toml, build.sh, manifest.json, src/lib.rs}` (copy the ClickHouse layout)
- Test: native `cargo test` inside `plugins/examples/elasticsearch` with an injectable HTTP transport (the SDK's `http` is an extern; wrap it in a `trait Transport` with a fake for tests, as ClickHouse's tests do around the reply rather than the call — add the trait here)

**Interfaces:**
- Manifest:
  - `id: "elasticsearch"`, `name: "Elasticsearch / OpenSearch"`, `icon: "search"`, `default_port: 9200`.
  - `standard_fields`: host, port, username, password; no database.
  - `options`:
    - `api_key` (Secret, "API key (id:key base64)");
    - `flavor` (Select `elasticsearch|opensearch`, default `elasticsearch`);
    - `max_rows_per_page` (Number, default `1000`).
  - `permissions.http_hosts: ["{connection.host}"]`.
  - `capabilities`:
    - `databases: false`, `schemas: false`;
    - `query_language: "sql"`, `sql_dialect: "ansi"`;
    - `cancel: false`, `ssh_tunnel: true`, `tls: true`;
    - `http_console`: `{ read_post_suffixes: ["/_search","/_count","/_msearch","/_mget","/_sql","/_field_caps","/_validate/query","/_explain","/_plugins/_sql"] }`;
    - `preview_template: "SELECT * FROM \"{table}\" LIMIT 100"`.
- Driver:
  ```rust
  struct Es { base: String, auth: Auth, flavor: Flavor, page: u32 }
  enum Auth { None, Basic(String /*b64*/), ApiKey(String) }
  fn connect(&mut self, p: ConnectParams) -> DriverResult<()>;          // GET / → version.number; error text never includes credentials
  fn list_tables(&mut self, _: Option<String>, _: Option<String>) -> DriverResult<Vec<TableInfo>>; // GET /_cat/indices?format=json&h=index,health,docs.count (skip names starting with "."), plus aliases from /_cat/aliases?format=json
  fn list_columns(&mut self, _: Option<String>, _: Option<String>, table: String) -> DriverResult<Vec<ColumnInfo>>; // GET /<index>/_mapping → flatten properties to dotted names with ES types
  pub(crate) fn redact(text: &str, secrets: &[&str]) -> String;
  ```
- The scheme is `https` when TLS is on, else `http`.

- [ ] **Step 1: Write failing tests** (native):
  - `connect_reads_version`;
  - `api_key_header_and_redaction`: with `api_key` set, the request carries `Authorization: ApiKey …` and no basic auth; a 401 body that echoes the header is redacted in the error;
  - `hidden_indices_are_skipped`;
  - `mapping_flattens_nested_properties` (`user.name: keyword`, `tags: text`).
- [ ] **Step 2:** `cd plugins/examples/elasticsearch && cargo test` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `./build.sh` produces `driver.wasm`.
- [ ] **Step 5:** Commit `feat(plugins): Elasticsearch plugin scaffold and metadata`.

### Task 4: Elasticsearch plugin: execute SQL and console requests

**Files:**
- Modify: `plugins/examples/elasticsearch/src/lib.rs`
- Test: native

**Interfaces:**
- Produces:
  ```rust
  fn execute(&mut self, r: ExecuteRequest) -> DriverResult<ExecuteReply>;
  enum Parsed { Sql(String), Console { method: String, path: String, body: Option<String> } }
  fn parse_request(text: &str) -> Result<Parsed, String>; // path must start with '/', must not start with "//", no scheme; else Err("Console requests use a path like GET /index/_search")
  fn sql_endpoint(flavor: Flavor) -> &'static str;          // "/_sql?format=json" | "/_plugins/_sql?format=jdbc"
  fn search_hits_to_output(body: &serde_json::Value) -> Option<ExecuteOutput>; // hits.hits → columns _index, _id, _score + flattened _source; aggregations → one JSON cell per agg
  ```
- Behaviour:
  - **SQL:**
    1. `POST <sql_endpoint>` with `{"query": sql, "fetch_size": page}`.
    2. Map `columns`/`rows` to `ExecuteOutput`.
    3. While `cursor` is present and rows < `max_rows`, POST `{"cursor": c}`.
    4. When finished early, `POST /_sql/close {"cursor": c}`.
  - **Console:** run the request.
    - For a `_search`-like response, return `search_hits_to_output`.
    - For other JSON, return one column `response` with pretty JSON (truncated at 1 MiB with a note).
    - For non-2xx, return an `Err` with the ES `error.reason`.

- [ ] **Step 1: Write failing tests:**
  - `sql_maps_columns_and_rows`;
  - `sql_cursor_pages_and_closes` (fake transport: 3 pages with `max_rows` reached on page 2 → the close request is sent);
  - `console_search_flattens_hits`;
  - `console_path_must_be_relative` (`GET http://x/…` and `GET //x/…` → Err);
  - `opensearch_uses_plugins_sql`;
  - `error_reason_is_surfaced`.
- [ ] **Step 2:** `cargo test` (plugin crate) → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(plugins): Elasticsearch SQL and console requests`.

### Task 5: End-to-end through the host

**Files:**
- Modify: `src/driver_api/wasm_host.rs` tests, or create `tests/plugin_elasticsearch.rs`. The test loads `plugins/examples/elasticsearch/driver.wasm` when it exists and skips with a message otherwise, the same way any existing ClickHouse host test is gated; check `grep -rn "clickhouse" src/driver_api tests`. Add an env-gated live test `TABULAR_TEST_ES_URL`.
- Test: as above

- [ ] **Step 1: Write failing tests:**
  - `es_plugin_loads_and_declares_console`: the manifest parses, `capabilities.http_console.is_some()`, and `resolve_icon(Some("search"))` is not the fallback.
  - Live, gated: `es_plugin_sql_and_search_against_server`. It creates an index through console `PUT`, which must be classified Write and run in Standard mode, then checks the `SELECT` count. It deletes the index afterwards.
- [ ] **Step 2:** `cargo test --test plugin_elasticsearch` → FAIL (before the wasm is built), then build.
- [ ] **Step 3:** Fix whatever the host integration reveals. Expected touch points: `execute.rs:1970` (console text on an SQL-language plugin must not be pre-split by the host SQL splitter; pass the whole text when `http_console` is set) and the diagnostics language mapping (`diagnostics_jobs.rs:261`: no SQL squiggles on console lines).
- [ ] **Step 4:** → PASS. With `TABULAR_TEST_ES_URL=http://127.0.0.1:9200`, the live test passes too.
- [ ] **Step 5:** Commit `test(plugins): Elasticsearch plugin end to end`.

### Task 6: Docs and follow-up engine plans

**Files:**
- Modify:
  - `docs/PLUGIN_DEVELOPMENT.md`: the `http_console` field, icon names, and Elasticsearch as the second worked example.
  - `docs/ADDING_A_DATABASE.md`: link to it.
  - `docs/USER_GUIDE.md`: installing the Elasticsearch plugin (Tools > Plugins > Drivers, install from folder), the console syntax, and the Safety behaviour.
  - `docs/WHATS_NEW.md`.
  - `docs/TABLEPRO_GAP_CHECKLIST.md` (L5 Elasticsearch done).
- Modify: `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 10. Add a status note listing the follow-ups below (this is a docs file inside the plans folder).

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(plugins): Elasticsearch plugin and console classification`.

---

## Follow-up engines (one plan each, not in this wave's scope)

| Engine | Kind | Why | Main risk |
|---|---|---|---|
| Oracle | Sidecar (native binary, JSON-RPC stdio, `sidecar.rs`) | The Wasm host has no TCP; Oracle's protocol (TNS) needs a native client | The `oracle` crate needs Oracle Instant Client at runtime (license, per-platform install). The alternative is a JDBC-free pure-Rust TNS client (immature). Needs an owner decision |
| Cassandra / ScyllaDB | Sidecar (`scylla` crate) | CQL native protocol over TCP | Paging state and token-aware routing; CQL is SQL-like, so `query_language: sql` with a CQL classifier entry |
| BigQuery | Wasm (REST `jobs.query`) | HTTP/JSON | Service-account JWT signing (RS256) inside Wasm, or a host-side OAuth helper; billing-safe dry run (`dryRun: true`) before every query |
| Snowflake | Wasm (SQL API v2) | HTTP/JSON | Key-pair JWT auth inside Wasm; async statement polling; `ExecuteReply::HttpTable` cannot express polling, so a host polling extension may be needed |

## Self-review notes

- Spec coverage: item 10 asks for new engines as plugins in the order Oracle, Elasticsearch, Cassandra, BigQuery, Snowflake. This plan covers the plugin path (Tasks 1-2 and 5) and one engine (Tasks 3-4). Elasticsearch goes first, ahead of Oracle, because Oracle cannot run in the Wasm host and needs a native-client decision. The order change is flagged for the owner.
