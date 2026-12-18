# Wave 2F: GraphQL Editor (Query + Variables, Schema Introspection, Autocomplete)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A GraphQL request has a query editor and a variables editor; Tabular builds the JSON body. "Fetch Schema" runs the standard introspection query with the request's URL, headers, auth and environment. The schema drives:
- field and argument autocomplete in the query editor;
- a searchable schema explorer.

**Architecture:**
- `GraphqlBody { query, variables, operation_name }` is stored on `HttpClientState` and `SavedRequest`. `RequestSpec` turns it into `{"query","variables","operationName"}` at send time.
- A new headless module tree `src/graphql/` holds:
  - `mod.rs`: the introspection query, schema model and parser;
  - `complete.rs`: a cursor-context analyser and completion list. It is pure and unit-tested.
- The UI lives in `src/window_egui/graphql_ui.rs`: split editors, a schema job, an explorer and a completion popup. The query editor reuses `http_client_widgets::render_code_view` with `Syntax::GraphQl`, which already exists; it is changed to also return the cursor.

**Tech Stack:** Rust 2024, `serde_json`, eframe/egui 0.36, `egui_icons`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.2 item 6 ("Editor GraphQL (query + variables, introspeksi skema, autocomplete)"). Gap row in §2.2: "WebSocket, SSE, gRPC, GraphQL introspeksi".

**Depends on:** Wave 2A Task 5 (`SendContext`, `send_blocking_with`) for the schema fetch.

## Findings this plan is based on (verified 2026-12-18 on `wave-0` @ `7520c97`)

- `HttpBodyType::GraphQL` exists (`src/models/structs.rs:36-49`). The body is free text in `body_text`, which the user must write as `{"query": "..."}` JSON:
  - the editor hint is `"{\n  \"query\": \"{ users { id name } }\"\n}"` (`src/http_client.rs:2207-2210`);
  - `build_request` sends `body_text` with `Content-Type: application/json` (`src/http_send.rs:290-292`);
  - code export does the same (`http_code_export.rs:179-182`).
- **Bug:** the Postman importer stores the bare GraphQL query in `body_text` (`http_collection.rs:1960-1968`). An imported GraphQL request therefore sends invalid JSON today, and the variables from Postman are dropped. Task 1 fixes this with the new model.
- Syntax highlighting for GraphQL exists: `Syntax::GraphQl` (`http_client_widgets.rs:152-159`) and `highlight_body_graphql` (`http_client.rs:4063`).
- `render_code_view_scrolled` (`http_client_widgets.rs:241`) builds `egui::TextEdit::multiline(..).show(ui)` (:301-316) but returns only `out.response.response`. The cursor (`out.cursor_range`) and galley needed for a popup are dropped.
- Sync packs body fields by hand (`sync/sync_http_requests.rs:424-428`, `body_data`). The new field must be added there, and to the exhaustive `SavedRequest` literal in `unpack_remote_request_with` (:469-494).
- Sends run on a background thread (`http_client::execute_request`, :3585-3606). The schema fetch uses the same pattern with its own receiver.

## Global Constraints

- Branch `roadmap/wave-2f-graphql` from `main` after 2A is merged; worktree `.worktrees/wave-0`. Merge into local `main` when done. Never `git stash`.
- Comments in Bahasa Indonesia; UI strings in English. Icons from `egui_icons::icons::ICON_*` (`ICON_SCHEMA`, `ICON_SYNC`, `ICON_SEARCH`, `ICON_FUNCTIONS`, `ICON_DATA_OBJECT` exist). Spacing and colours from `style::tokens` / `style::Tone`.
- New user-facing actions: a `MENUS` entry plus `PALETTE_COMMANDS` and `NEW_COMMANDS` (`app_menu.rs:936`); tab-scoped commands use `split_view::focused_tab_index(t)`.
- `src/graphql/` is headless. The schema fetch is a network call: only on the user's click, on a background thread, with the result applied to the tab that asked (by tab id).
- The fetched schema is kept in memory per tab, never written to disk or sent to the AI. Introspection responses can be large; parsing happens on the fetch thread.
- Backwards compatibility: requests saved with the old JSON-in-`body_text` form keep working (Task 1 migration). `SavedRequest.graphql` is skipped when empty.
- Gates per task: both clippy runs, `rustfmt --edition 2024 <files>`, `cargo test --lib graphql` and the task filters; full `cargo test` at the end. UI tasks: `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`.

## Review Focus

1. **Invalid variables JSON blocks the send** with "GraphQL variables are not valid JSON: <serde message>". Nothing is sent. Empty variables send `{}`. Test: `invalid_variables_fail_before_sending` (Task 1).
2. **Old requests still send the same bytes.**
   - A saved request whose `body_text` is `{"query":"{ a }","variables":{"x":1}}` migrates to query `{ a }` and variables `{"x": 1}`.
   - A bare query in `body_text` (from the Postman importer) migrates to the query.
   - Neither case is sent twice-wrapped.

   Test: `legacy_body_text_migrates` (Task 1).
3. **A server with introspection disabled** (an error JSON or 400) shows "Schema not available: <server message>". The editor keeps working without completion. Test: `introspection_errors_are_reported` (Task 2).
4. **Completion never suggests across strings or comments**, and never panics on half-typed or unbalanced queries (`{ user(id: "x{" ` or a lone `}`). Test: `context_ignores_strings_and_comments`, `unbalanced_input_is_safe` (Task 3).
5. **`{{var}}` placeholders inside the query or variables are substituted before sending**, as for any body. They do not break the variables JSON check: the check runs after substitution. Test: `vars_substituted_before_json_check` (Task 1).

---

### Task 1: GraphQL body model and send

**Files:**
- Create: `src/graphql/mod.rs` (model part; register `pub mod graphql;` in `src/lib.rs`)
- Modify:
  - `src/models/structs.rs`: `HttpClientState` :143, `Default` :289;
  - `src/http_collection.rs`: `SavedRequest` :22-79, `apply_saved_request` :914, `update_request_from_state` :970, Postman import :1960-1968;
  - `src/http_send.rs`: `RequestSpec` :11-35, `from_state` :113, `from_saved` :169, `with_vars` :193, `build_request` :289-292;
  - `src/sync/sync_http_requests.rs`: :424-428 and :469-494;
  - `src/http_code_export.rs`: :179-182.
- Test: `src/graphql/mod.rs`, `src/http_send.rs`, `src/http_collection.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
  #[serde(default)]
  pub struct GraphqlBody { pub query: String, pub variables: String, pub operation_name: String }
  impl GraphqlBody {
      pub fn is_empty(&self) -> bool;
      /// Body JSON siap kirim; variables kosong → {}.
      pub fn to_json_body(&self) -> Result<String, String>;
      /// Bentuk lama: body_text JSON {"query",..} atau query polos.
      pub fn from_legacy_body_text(text: &str) -> GraphqlBody;
  }
  // HttpClientState / SavedRequest: pub graphql: GraphqlBody (SavedRequest: skip_serializing_if is_empty)
  // RequestSpec: pub graphql: Option<GraphqlBody>
  ```
- Send rules:
  - `from_state`/`from_saved` set `spec.graphql = Some(..)` when `body_type == GraphQL` and the query is not empty; otherwise `None`, and `body_text` is used as today.
  - `with_vars` substitutes inside `graphql.query`, `graphql.variables` and `graphql.operation_name`.
  - `build_request` calls `to_json_body()`. An `Err` becomes the request error, before anything is sent.
- Migration in `apply_saved_request` and in `HttpClientState` load: when `body_type == GraphQL`, `graphql.is_empty()` and `body_text` is not empty → `graphql = from_legacy_body_text(&body_text)`. `body_text` is left untouched, so downgrading stays possible.
- The Postman import fills `graphql.query` and `graphql.variables` from `body.graphql`.
- Sync adds `"graphql"` to `body_data`.
- Code export uses `to_json_body()`. On error, it falls back to `body_text` with a comment.

- [ ] **Step 1: Write failing tests:**
  - `to_json_body_wraps_query_and_variables`: query `{ a }` and variables `{"x":1}` → JSON with `query`, `variables.x == 1`, and no `operationName` when empty.
  - `invalid_variables_fail_before_sending` (`http_send.rs`, capture server): no connection is made, and the error message matches.
  - `legacy_body_text_migrates`: both forms.
  - `vars_substituted_before_json_check`: variables `{"id": {{id}}}` with `id=5` → sends `{"id":5}`.
  - `postman_graphql_keeps_variables` (`http_collection.rs`).
- [ ] **Step 2:** `cargo test --lib -- graphql http_send http_collection` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): GraphQL query and variables body`.

### Task 2: Introspection and schema model

**Files:**
- Modify: `src/graphql/mod.rs`
- Test: same file, with an inline introspection fixture of about 6 types

**Interfaces:**
- Produces:
  ```rust
  pub const INTROSPECTION_QUERY: &str = "…"; // IntrospectionQuery standar graphql-js: types, fields(includeDeprecated), args, inputFields, enumValues, possibleTypes, description, ofType 8 tingkat; tanpa directives
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub enum TypeRef { Named(String), NonNull(Box<TypeRef>), List(Box<TypeRef>) }
  impl TypeRef { pub fn named(&self) -> &str; pub fn display(&self) -> String; }   // "[User!]!"
  #[derive(Clone, Debug, PartialEq)] pub struct GqlArg { pub name: String, pub ty: TypeRef, pub default: Option<String> }
  #[derive(Clone, Debug, PartialEq)] pub struct GqlField { pub name: String, pub args: Vec<GqlArg>, pub ty: TypeRef, pub description: String, pub deprecated: bool }
  #[derive(Clone, Debug, PartialEq)] pub enum GqlKind { Object, Interface, Union, Enum, InputObject, Scalar }
  #[derive(Clone, Debug, PartialEq)] pub struct GqlType { pub name: String, pub kind: GqlKind, pub fields: Vec<GqlField>,
                                                          pub input_fields: Vec<GqlArg>, pub enum_values: Vec<String>, pub possible_types: Vec<String>, pub description: String }
  #[derive(Clone, Debug, Default, PartialEq)]
  pub struct GqlSchema { pub query_type: Option<String>, pub mutation_type: Option<String>, pub subscription_type: Option<String>,
                         pub types: std::collections::BTreeMap<String, GqlType> }
  impl GqlSchema { pub fn field(&self, type_name: &str, field: &str) -> Option<&GqlField>; pub fn user_types(&self) -> impl Iterator<Item = &GqlType>; }  // tanpa "__*"
  pub fn introspection_body() -> String;                           // {"query": INTROSPECTION_QUERY}
  pub fn parse_introspection(body: &str) -> Result<GqlSchema, String>;
  ```
- `parse_introspection` reads `data.__schema`. Errors:
  - top-level `errors` and no `data` → `Err("Schema not available: <errors[0].message>")`;
  - not JSON → `Err("Schema not available: the server did not return JSON")`.
- The `ofType` chain is followed to depth 8. Unknown kinds are skipped.

- [ ] **Step 1: Write failing tests:**
  - `parses_types_fields_args`: `Query.user(id: ID!): User`, `User.posts: [Post!]!` → `display() == "[Post!]!"` and `named() == "Post"`.
  - `introspection_errors_are_reported`: `{"errors":[{"message":"introspection disabled"}]}`, plus non-JSON.
  - `user_types_hide_meta_types`.
- [ ] **Step 2:** `cargo test --lib graphql` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(graphql): introspection query and schema model`.

### Task 3: Completion engine (headless)

**Files:**
- Create: `src/graphql/complete.rs`
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub enum GqlContext {
      Root,                                       // di luar kurung kurawal: kata kunci operasi
      Selection { type_name: String },            // di dalam selection set tipe ini
      Arguments { type_name: String, field: String },
      TypeCondition,                              // setelah "... on " / "fragment X on "
      Unknown,
  }
  #[derive(Clone, Debug, PartialEq)]
  pub struct CompletionItem { pub label: String, pub detail: String, pub insert: String }
  pub struct Completions { pub items: Vec<CompletionItem>, pub replace: std::ops::Range<usize> /* byte range awalan */ }
  pub fn context_at(schema: &GqlSchema, query: &str, cursor: usize) -> GqlContext;
  pub fn complete(schema: &GqlSchema, query: &str, cursor: usize) -> Completions;
  ```
- Algorithm. The pass scans `query[..cursor]` (byte index clamped to a char boundary) left to right:
  1. **Tokens it skips.** `"…"` strings (with escapes), `"""…"""` block strings and `#` comments to end of line. A cursor inside a string or comment gives `Unknown`.
  2. **Operation type.** The keyword before the first `{` (`query`, `mutation` or `subscription`; a bare `{` means query) selects the root type.
  3. **Selection stack.** It keeps a stack of type names.
     - On `{`, it pushes the named type of the last field name seen at the current level, looked up in the type on top of the stack; the root type is pushed at depth 0.
     - On `}`, it pops; popping an empty stack is ignored.
     - An unknown field pushes `""`, and an empty type gives `Unknown`.
  4. **Arguments.** Inside `(` after a field name, the context is `Arguments`. It ends at `)`.
  5. **Type conditions.** After `on` that follows `...` or `fragment <name>`, the context is `TypeCondition`.
- Items per context:
  - `Selection`: fields of the type, plus `__typename`, plus `...` fragment spreads when the type is an interface or union. Detail is `field(args): Type`, and deprecated fields are last. Insert is the field name, plus ` { }` when its named type is an object.
  - `Arguments`: argument names, inserted as `name: `.
  - `TypeCondition`: object, interface and union type names.
  - `Root`: `query`, `mutation`, `subscription` and `fragment`.
- Filtering: the identifier prefix before the cursor filters the items (case-insensitive prefix first, then contains). It also sets `replace`.

- [ ] **Step 1: Write failing tests**, on the Task 2 fixture schema:
  - `root_offers_operation_keywords`.
  - `top_level_selection_offers_query_fields`: `{ us|` → `user` (with `replace` covering `us`).
  - `nested_selection_uses_field_type`: `{ user(id: 1) { po| } }` → `posts`.
  - `arguments_offer_arg_names`: `{ user(| ` → `id`.
  - `mutation_uses_mutation_type`.
  - `type_condition_offers_types`.
  - `context_ignores_strings_and_comments`: a cursor inside `"…{"` → `Unknown`, and `# {` does not push.
  - `unbalanced_input_is_safe`: `}}}{`, `{ user(id: "x{" `, an empty string and a cursor past the end → no panic.
- [ ] **Step 2:** `cargo test --lib graphql::complete` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(graphql): cursor-aware completion`.

### Task 4: GraphQL editor UI, schema job and explorer

**Files:**
- Create: `src/window_egui/graphql_ui.rs`
- Modify:
  - `src/http_client_widgets.rs` :231-330: add `render_code_view_output` returning the `TextEditOutput`; `render_code_view` and `render_code_view_scrolled` become thin wrappers with unchanged behaviour;
  - `src/http_client.rs`: the body panel GraphQL branch :2200-2214 calls `graphql_ui::render_graphql_body`; `render_http_client` polls the schema job;
  - `src/models/structs.rs`: `HttpClientState` transient `graphql_ui: GraphqlUiState`;
  - `src/window_egui/app_menu.rs`.
- Test: `src/window_egui/graphql_ui.rs`, `app_menu` tests

**Interfaces:**
- Produces:
  ```rust
  pub fn render_code_view_output(ui: &mut egui::Ui, text: &mut dyn egui::TextBuffer, opts: CodeView<'_>) -> egui::text_edit::TextEditOutput;
  #[derive(Default)]
  pub(crate) struct GraphqlUiState {
      pub schema: Option<Arc<GqlSchema>>, pub schema_url: String, pub schema_error: Option<String>,
      pub fetching: Option<std::sync::mpsc::Receiver<Result<GqlSchema, String>>>,
      pub explorer_open: bool, pub explorer_filter: String,
      pub popup: Option<CompletionPopup>, pub variables_ratio: f32,     // 0.3
  }
  pub(crate) struct CompletionPopup { pub items: Vec<CompletionItem>, pub replace: Range<usize>, pub selected: usize }
  pub(crate) fn render_graphql_body(ui: &mut egui::Ui, state: &mut HttpClientState, ctx: &SendContext);
  pub(crate) fn start_schema_fetch(state: &mut HttpClientState, ctx: SendContext);
  /// Terapkan pilihan completion ke teks; mengembalikan posisi kursor baru (char).
  pub(crate) fn apply_completion(text: &mut String, replace: Range<usize>, insert: &str) -> usize;
  ```
- **Layout.** A toolbar on top:
  - "Fetch Schema" (`ICON_SCHEMA`);
  - the status: "No schema", "Fetching…", "Schema: 42 types" in `Tone::Success`, or the error in `Tone::Danger`;
  - "Schema Explorer" (`ICON_SEARCH`), a toggle;
  - an operation name field.

  Below it, the query editor (`Syntax::GraphQl`), and under that a resizable "Variables" editor (`Syntax::Json` with the JSON error line, the same `json_error` used today at :2113).
- **Schema fetch.** `RequestSpec::from_state(state)` with `graphql = None`, `body_type = Json` and `body_text = introspection_body()`, then the usual `with_vars` and `with_env_host`. A thread runs `send_blocking_with(&ctx, spec)` and then `parse_introspection`. The result is kept only if `state.url` still equals `schema_url`.
- **Completion popup.**
  - It opens on Ctrl+Space, or after typing an identifier character, `{` or `(`, when a schema is loaded and `complete` returns items.
  - It is an `egui::Area` anchored at the cursor rect from the galley.
  - Keys: Up/Down move, Enter/Tab apply, Esc closes.
  - It closes on focus loss.
  - Key events are consumed only while it is open, so Cmd+Enter still sends.
- **Explorer.** A right-hand panel inside the body area, about 260 px. It lists the root types first, then the others, filtered. Expanding a type lists its fields with the type display. Clicking a field inserts its name at the cursor.
- **Menu.** Tools → "Fetch GraphQL Schema" with key `"HTTP: Fetch GraphQL Schema"`. It needs a focused HTTP tab whose body type is GraphQL; otherwise the toast reads "Open a GraphQL request first".

- [ ] **Step 1: Write failing tests:**
  - `apply_completion_replaces_prefix`.
  - `render_code_view_wrappers_unchanged`: the existing `http_client_widgets` tests pass.
  - `fetch_schema_command_requires_graphql_tab`, with the key in `NEW_COMMANDS`.
  - `stale_schema_result_is_dropped`: change `state.url` before applying → `schema` stays `None`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. UI gates are green. Manual check against `https://countries.trevorblades.com/graphql` (public, no auth):
  - Fetch Schema;
  - type `{ countries { ` and get completions (`code`, `name`, …);
  - send with variables;
  - break the variables JSON → the send is blocked with the message.

  Take a screenshot with a temporary example and a scratch `HOME`/`TABULAR_DATA_DIR`, then delete the example.
- [ ] **Step 5:** Commit `feat(http): GraphQL editor with schema explorer and autocomplete`.

### Task 5: Docs and roadmap

**Files:**
- Modify: `docs/HTTP_API_REPOSITORY.md` (section "GraphQL"), `docs/WHATS_NEW.md`, roadmap §3.2 item 6 (mark done)
- [ ] **Step 1:** Write the docs. Cover:
  - where variables go;
  - that `{{env}}` placeholders work in both editors;
  - that schemas stay in memory per tab;
  - what to do when introspection is disabled (the server's SDL is not supported yet; see Out of scope).
- [ ] **Step 2:** Full gates: both clippy runs, `cargo fmt --all --check`, `cargo test`.
- [ ] **Step 3:** Commit `docs(http): GraphQL editor`. Merge into local `main`.

## Out of scope (and why)

- **Loading a schema from an SDL file** (`schema.graphql`) when introspection is disabled. It needs an SDL parser. This is a good follow-up when a user hits disabled introspection, since the completion engine takes any `GqlSchema`.
- **GraphQL subscriptions over WebSocket** (`graphql-ws` protocol). This builds on Wave 2G's WebSocket session and is left for after it.
- **Query validation squiggles.** Completion covers the main need. Validation would duplicate a full GraphQL validator.
