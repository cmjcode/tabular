# Wave 2D: Collection Import and Export (OpenAPI/Swagger, Insomnia, HAR, Postman v2.1)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:**
- Import an OpenAPI 3 or Swagger 2 spec (JSON or YAML, from a file or a URL) as a collection, and re-sync that collection when the spec changes without losing the user's edits.
- Import Insomnia exports (v4 JSON, v5 YAML) and HAR files.
- Export a collection as Postman v2.1 (credentials stripped by default) or as OpenAPI 3.

**Architecture:**
- A new headless module tree `src/http_import/`:
  - `mod.rs`: format detection, the shared result type, and YAML → `serde_json::Value` through the existing `repo_setup::yaml` parser;
  - `openapi.rs`: OpenAPI 3, Swagger 2, local `$ref`, sample bodies;
  - `resync.rs`, `insomnia.rs`, `har.rs`;
  - `export_postman.rs`, `export_openapi.rs`.
- Every importer returns `HttpWorkspace`s built from the existing model (`http_collection.rs`); no new storage.
- The UI wires entries into the APIs sidebar "+" menu, the collection context menu and the Tools menu. Parsing and URL fetching run in `spawn_then`.

**Tech Stack:** Rust 2024, `serde_json`, `url` 2.5, the in-tree YAML subset parser (`src/repo_setup/yaml.rs`), `rfd`, eframe/egui 0.36.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.2 item 2 ("OpenAPI 3 / Swagger 2: impor menjadi koleksi, ekspor koleksi, sinkron ulang saat spec berubah. Impor Insomnia dan HAR; ekspor Postman v2.1."). Gap row in §2.2: "Impor/ekspor OpenAPI/Swagger, Insomnia, HAR; ekspor koleksi" (`src/http_collection.rs`). Wave 6 item 2 (contract tests against OpenAPI) builds on the parser from this plan.

## Findings this plan is based on (verified 2026-12-18 on `wave-0` @ `7520c97`)

- Importers today: Yaak (`http_collection.rs:1003`), Postman collection/environment (`import_postman_json`, :1539), and Flexurio (`flexurio_import.rs:400`). Each returns `{ workspaces, total_requests, warnings }`; see `PostmanImportResult` (:1525) and `FlexurioImportResult` (`flexurio_import.rs:189`).
- No exporter exists. `grep -rn "openapi\|swagger" src` finds only `ai_tool_calling.rs`.
- UI entry points:
  - the APIs sidebar "+" menu (`src/window_egui/app_impl.rs:1488-1500`: "⬇ Import Yaak", "⬇ Import Postman", "⬇ Import Flexurio NoCode", still emoji);
  - the flags `show_postman_import_dialog` etc., consumed by `sidebar_collection.rs:809-856`, which opens `rfd` and parses **on the UI thread**;
  - the collection header context menu (`src/sidebar_collection.rs:403-440`).
- Model:
  - `HttpWorkspace { id, name, requests, folders, environments, auth }` (`http_collection.rs:326-342`);
  - `HttpFolder { id, name, parent_folder_id, requests, children, repo_url, auth }` (:170-190);
  - `SavedRequest` has `route: Option<String>`, the "path template (`/users/{id}`)" (:69-72), and `description`.
  - Persistence: `save_workspaces` (:525) writes `<data dir>/http_collections/<id>.json`; ids come from `unique_id(prefix)` (:593).
- The Postman parser handles bodies `raw`/`urlencoded`/`formdata`/`graphql` (`parse_postman_body`, :1872-1972) and auth with extras (`parse_postman_auth` :1973, `parse_postman_auth_extra` :2092). This is the inverse mapping the Postman exporter must match, so a round-trip test is possible.
- YAML: `repo_setup::yaml::parse(text) -> Yaml` (`src/repo_setup/yaml.rs:109`).
  - `Yaml::{Null, Str, List, Map}` (:23): every scalar is a string.
  - Supported: block maps and lists, flow `[]`/`{}`, block scalars `|`/`>`, anchors, aliases, merge keys.
  - Not supported: multi-line plain scalars and tags.
  - It caps depth (64) and alias expansion (100k).

  This is enough for typical OpenAPI and Insomnia v5 files, so no new YAML crate is needed.
- Production safety: environment hosts are applied at send time by `http_env::apply_host_to_url` (`http_env.rs:425`). Imported requests can therefore carry the literal server URL, and the environment switcher still redirects them.
- Secrets in collection files: `save_workspaces` writes `SavedRequest` auth fields in plaintext JSON. This is existing behaviour, unchanged here; see Out of scope. The exporters must therefore strip credentials by default.

## Global Constraints

- Branch `roadmap/wave-2d-import-export` from `main` in `.worktrees/wave-0`. Merge into local `main` when done. Never `git stash`. Independent of 2A-2C except Task 9, which uses `http_send::send_blocking`; that works with or without 2A.
- Comments in Bahasa Indonesia; UI strings in English. Icons from `egui_icons::icons::ICON_*` (`ICON_UPLOAD_FILE`, `ICON_FILE_DOWNLOAD`, `ICON_SYNC`, `ICON_API`, `ICON_IMPORT_EXPORT` exist in 0.0.1). New menu items use icons, not emoji. The three existing import items at `app_impl.rs:1488-1500` move to `ICON_DOWNLOAD` in the same edit; lower `tests/emoji_icon_baseline.txt` for `app_impl.rs` accordingly.
- New user-facing actions: a `MENUS` entry plus `PALETTE_COMMANDS` and `NEW_COMMANDS` (`app_menu.rs:936`).
- `src/http_import/` is headless: no `window_egui`, no `&mut Tabular`, and no network. The URL fetch lives in the UI job.
- Parsing, file reading and fetching run off the UI thread (`Tabular::spawn_then`, `window_egui/ui_tasks.rs:52`, with `tokio::task::spawn_blocking` inside). Only the file pickers (`rfd`) run on the UI thread, as today.
- Import never overwrites an existing collection silently. Re-sync shows a summary and asks through `style::confirm_dialog_with` before writing. Exports with credentials need an explicit check box.
- A failed save or export is reported (`toasts.error`), never claimed.
- Importers never panic on hostile input. Limits:
  - YAML depth and alias limits come from `repo_setup::yaml`;
  - `$ref` resolution is depth-capped at 32 and cycle-guarded;
  - HAR entries are capped at 5,000;
  - sample bodies are depth-capped at 8.
- Gates per task: both clippy runs, `rustfmt --edition 2024 <files>`, `cargo test --lib http_import`; full `cargo test` at the end. UI task: `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`.

## Review Focus

1. **Re-sync keeps user edits.** A header value, an auth setting, a body text or a renamed request that the user changed survives a re-sync. Operations removed from the spec are moved to a folder "Removed from spec", never deleted. Test: `resync_keeps_user_edits_and_moves_removed` (Task 4).
2. **A cyclic `$ref`** (`Node.children: [Node]`) imports with a finite sample body, and the import finishes. Test: `cyclic_ref_terminates` (Task 2).
3. **A Postman export without "Include credentials"** contains no bearer token, password, API key value, client secret, AWS secret or OAuth token anywhere in the JSON. Test: `export_strips_every_secret_field` (Task 7). The test iterates `HttpAuthExtra::SECRET_FIELD_NAMES` so new secret fields are covered automatically.
4. **A HAR file from a browser session** does not import `Cookie` or `Authorization` header values. It does not import HTTP/2 pseudo-headers (`:authority`). Each URL is split into a base URL plus param rows. Test: `har_drops_cookies_auth_and_pseudo_headers` (Task 6).
5. **A YAML spec the subset parser cannot read** gives a clear error ("Could not read this YAML file … export the spec as JSON"). It is never an empty collection that looks like success. Test: `unreadable_yaml_is_an_error` (Task 1).

---

### Task 1: Format detection and YAML adapter

**Files:**
- Create: `src/http_import/mod.rs` (register `pub mod http_import;` in `src/lib.rs` next to `pub mod http_send;` :102)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum ImportFormat { OpenApi3, Swagger2, InsomniaV4, InsomniaV5, Har, Postman, Unknown }
  #[derive(Debug, Default)]
  pub struct ImportResult { pub workspaces: Vec<HttpWorkspace>, pub total_requests: usize, pub warnings: Vec<String> }
  /// Teks file → JSON (JSON langsung, selain itu YAML subset).
  pub fn parse_document(text: &str) -> Result<serde_json::Value, String>;
  pub fn yaml_to_json(y: &crate::repo_setup::yaml::Yaml) -> serde_json::Value;   // semua scalar jadi string
  pub fn detect(doc: &serde_json::Value) -> ImportFormat;
  /// Import apa pun yang dikenali; Postman diteruskan ke http_collection::import_postman_json.
  pub fn import_any(text: &str, source_name: &str) -> Result<ImportResult, String>;
  // helper bersama untuk importer:
  pub(crate) fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str>;
  pub(crate) fn as_bool(v: &Value) -> bool;     // true, "true", "yes"
  ```
- Detection rules:
  - a string `openapi` starting with `3` → `OpenApi3`;
  - `swagger == "2.0"` → `Swagger2`;
  - `_type == "export"` with `__export_format == 4` → `InsomniaV4`;
  - `type` starting with `collection.insomnia.rest/5` → `InsomniaV5`;
  - `log.entries` is an array → `Har`;
  - `info._postman_id`, `info.schema` containing `getpostman`, or a top-level `item` → `Postman`.
- `parse_document` returns `Err("Could not read this YAML file; export the spec as JSON and try again")` when the YAML result is not a `Map`, or is a map without any key the detector knows.

- [ ] **Step 1: Write failing tests:**
  - `detects_each_format`, with a minimal document for each format.
  - `yaml_spec_parses_to_json`: a 15-line OpenAPI YAML with a block scalar description → `doc["paths"]["/pets"]["get"]["summary"] == "List pets"`.
  - `unreadable_yaml_is_an_error`.
  - `unknown_json_is_unknown`.
- [ ] **Step 2:** `cargo test --lib http_import` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-import): format detection and YAML adapter`.

### Task 2: OpenAPI 3 import

**Files:**
- Create: `src/http_import/openapi.rs`
- Test: same file (fixtures as inline `r#"…"#` JSON strings)

**Interfaces:**
- Produces:
  ```rust
  pub fn import_openapi3(doc: &Value, source_name: &str) -> Result<ImportResult, String>;
  pub(crate) fn resolve_ref<'a>(root: &'a Value, v: &'a Value) -> Option<&'a Value>;   // hanya "#/..."; JSON Pointer ~0 ~1
  pub(crate) fn sample_from_schema(root: &Value, schema: &Value, depth: usize, seen: &mut Vec<String>) -> Value;
  pub(crate) fn path_to_tabular(path: &str) -> String;    // "/pets/{petId}" → "/pets/{{petId}}"
  ```
- Mapping:
  - **Workspace.** Name `info.title`, or `source_name` when the title is empty. One workspace per spec.
  - **Base URL.** `servers[0].url` with `{var}` replaced by `servers[0].variables[var].default`. A relative URL (`/v1`) gets the prefix `{{base_url}}`, plus the warning "The spec has a relative server URL; set base_url in the project environment". No servers → `{{base_url}}`.
  - **Folders.** One per first tag, in spec `tags` order, then in first-use order. Operations without a tag go to the workspace root.
  - **Request basics.**
    - name: `summary`, else `operationId`, else `"<METHOD> <path>"`;
    - `url = base + path_to_tabular(path)`, `route = Some(path)`;
    - `description = summary + "\n\n" + description`, trimmed;
    - methods: GET/POST/PUT/DELETE/PATCH/HEAD/OPTIONS. `TRACE` is skipped with a warning.
  - **Parameters.** Path-level and operation-level parameters are merged; the operation wins on `(name, in)`.
    - `in: query` → `params (name, example|default|"", required)`;
    - `in: header` → `headers (name, example|default|"", required)`;
    - `in: cookie` is skipped, with the warning "Cookie parameters were not imported (use the cookie jar)".
  - **Request body.** `requestBody.content`, in this order:
    1. `application/json` (or any `+json`) → `Json`, with `example`, else the first `examples.*.value`, else the schema `example`, else `sample_from_schema`, pretty-printed;
    2. `application/x-www-form-urlencoded` → `UrlEncoded` rows from the object properties;
    3. `multipart/form-data` → `MultiPart` text rows, plus `form_files` rows `(name, "", false)` for `format: binary` properties;
    4. `application/xml` / `text/xml` → `Xml` with empty text;
    5. `application/octet-stream` → `BinaryFile`;
    6. anything else → `OtherText`.
  - **Sample values.**
    - `$ref` is followed; a ref already in `seen` or `depth > 8` yields `null`.
    - `allOf` merges the object properties.
    - `oneOf`/`anyOf` take the first entry; `enum` takes the first value.
    - Strings by format: `date-time` → `"2024-01-01T00:00:00Z"`, `date` → `"2024-01-01"`, `uuid` → `"00000000-0000-0000-0000-000000000000"`, `email` → `"user@example.com"`, anything else → `"string"`.
    - `integer`/`number` → `0`, `boolean` → `true`, `array` → `[sample(items)]`.
  - **Security.** Root `security[0]` maps to `workspace.auth` through `components.securitySchemes`:
    - `http bearer` → `BearerToken`;
    - `http basic` → `BasicAuth`;
    - `apiKey` in header/query → `ApiKey` (name, in_header);
    - `oauth2.clientCredentials` → `OAuth2` with grant `ClientCredentials` and `oauth2_token_url = tokenUrl`;
    - `oauth2.password` → grant `Password`;
    - `oauth2.authorizationCode` → grant `Manual`, with the token URL set and the warning "Authorization code flow: get the token manually". Wave 2E Task 2 changes this to the new grant.
    - `openIdConnect` → grant `Manual` with a warning.

    All values are empty: secrets are never in specs. Operation-level `security: []` → `NoAuth`. An operation-level scheme different from the root one → that request's own auth. Everything else → `InheritParent`.
  - **`source`** stays `None`. `openapi_source` is set by the caller (Task 4).

- [ ] **Step 1: Write failing tests**, on a Petstore-like fixture with 3 paths, tags, path/query/header params, `components.schemas` with `$ref`, and `bearerAuth`:
  - `imports_paths_tags_and_params`: folder names; the request `GET /pets/{petId}` has URL `https://api.test/v1/pets/{{petId}}`, `route == "/pets/{petId}"`, and query `limit` disabled.
  - `json_body_from_schema_sample`: `POST /pets` → a body with keys from `Pet` (`id: 0`, `name: "string"`).
  - `security_maps_to_workspace_auth`, plus `operation_security_empty_is_no_auth`.
  - `cyclic_ref_terminates`: schema `Node { children: [ $ref Node ] }` → finishes, with `children[0].children == [null]` or depth-capped.
  - `server_variables_are_substituted`.
  - `relative_server_url_warns`.
- [ ] **Step 2:** `cargo test --lib http_import::openapi` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-import): OpenAPI 3 to collection`.

### Task 3: Swagger 2 import

**Files:**
- Modify: `src/http_import/openapi.rs`
- Test: same file

**Interfaces:**
- Produces: `pub fn import_swagger2(doc: &Value, source_name: &str) -> Result<ImportResult, String>`. It reuses the Task 2 helpers.
- Swagger 2 differences:
  - **Base URL.** `schemes[0]` (default `https`) + `host` + `basePath`. No host → `{{base_url}}` + `basePath`.
  - **Body parameter.** `in: body` gives the body. Its `schema` is sampled as in Task 2, with the content type from `consumes` (operation, else root).
  - **Form parameters.** `in: formData` gives `UrlEncoded` rows, or `MultiPart` when `consumes` has `multipart/form-data` or a parameter has `type: file` (file rows).
  - **Definitions.** `$ref` points at `#/definitions/...`, and `resolve_ref` already handles it.
  - **Security.** `securityDefinitions`:
    - `basic` → `BasicAuth`;
    - `apiKey` → `ApiKey`;
    - `oauth2 flow: application` → `ClientCredentials`;
    - `oauth2 flow: password` → `Password`;
    - `oauth2 flow: accessCode` → `Manual` + the warning, as in Task 2.

- [ ] **Step 1: Write failing tests:** `swagger2_base_url_from_host_and_base_path`, `swagger2_body_param_becomes_json_body`, `swagger2_formdata_file_becomes_multipart_file_row`, `swagger2_security_definitions`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement. Route `import_any` for `OpenApi3`/`Swagger2`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-import): Swagger 2 to collection`.

### Task 4: Re-sync from the spec

**Files:**
- Create: `src/http_import/resync.rs`
- Modify: `src/http_collection.rs` (`HttpWorkspace` :326 gets `#[serde(default, skip_serializing_if = "Option::is_none")] pub openapi_source: Option<OpenApiSource>`)
- Test: `src/http_import/resync.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]   // di http_collection.rs
  pub struct OpenApiSource { pub location: String /* path file atau URL */, pub spec_hash: String /* sha256 hex teks spec */, pub synced_at: i64 }
  pub struct ResyncPlan {
      pub added: Vec<(Option<String> /*nama folder*/, SavedRequest)>,
      pub updated: Vec<(String /*id lama*/, SavedRequest /*hasil gabung*/)>,
      pub removed: Vec<String /*id*/>,
      pub unchanged: usize,
  }
  impl ResyncPlan { pub fn is_empty(&self) -> bool; pub fn summary(&self) -> String; }  // "Add 3, update 5, move 1 to \"Removed from spec\""
  pub fn plan_resync(existing: &HttpWorkspace, fresh: &HttpWorkspace) -> ResyncPlan;
  pub fn apply_resync(ws: &mut HttpWorkspace, plan: ResyncPlan);
  pub const REMOVED_FOLDER: &str = "Removed from spec";
  ```
- Operations are matched by `(method, route)`. Requests without `route` are never touched.
- Merging an existing request with its fresh version:
  - from the spec: `url` (with the existing URL's scheme+host kept when they differ, so user host changes survive), `method`, `route`, `description`;
  - from the user: `name`, auth, `script`, and the values of existing param and header rows; rows the spec adds are appended;
  - body: `body_text` stays unless it is empty, and `body_type` stays unless it is `NoBody`.
  - A request counts as "updated" only when the merge changes something.
- Added requests go into their tag folder. A missing folder is created with `unique_id("folder")`.
- Removed requests move into `REMOVED_FOLDER` (created at the root once) with their content unchanged.
- The `spec_hash` check (same hash → "Already up to date") happens in the UI before planning.

- [ ] **Step 1: Write failing tests:**
  - `resync_keeps_user_edits_and_moves_removed`. Import fixture v1, then edit the request: rename it, set the header `X-Tenant = acme`, and change the URL host to `http://localhost:8080`. Then plan with fixture v2, where one operation is added, one removed, and one gets a new query param:
    - the edits survive;
    - the new param row is appended;
    - the added operation is in its folder;
    - the removed one is in "Removed from spec";
    - `summary()` reads "Add 1, update 1, move 1 to \"Removed from spec\"".
  - `identical_spec_plans_nothing`.
  - `requests_without_route_are_untouched`.
  - `old_workspace_json_without_source_parses`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-import): re-sync a collection from its OpenAPI spec`.

### Task 5: Insomnia import (v4 JSON, v5 YAML)

**Files:**
- Create: `src/http_import/insomnia.rs`
- Test: same file

**Interfaces:**
- Produces: `pub fn import_insomnia_v4(doc: &Value) -> Result<ImportResult, String>`, `pub fn import_insomnia_v5(doc: &Value, source_name: &str) -> Result<ImportResult, String>`, `pub(crate) fn convert_template(s: &str) -> String`.
- Template conversion: `{{ _.base_url }}` and `{{_.x}}` become `{{base_url}}`/`{{x}}`. Insomnia template tags (`{% … %}`) are kept as text, with one warning per import: "Insomnia template tags were kept as text".
- **v4 resources.**
  - `workspace` → `HttpWorkspace`.
  - `request_group` → `HttpFolder`; the tree comes from `parentId`.
  - `request` → `SavedRequest`, built from:
    - `method`, `url`;
    - `parameters[{name,value,disabled}]`, `headers[...]`;
    - `body.mimeType`: `application/json` → Json `text`, `application/x-www-form-urlencoded` → `params`, `multipart/form-data` → `params` (rows with `type: file` → `form_files` with their `fileName`), `application/graphql` → `GraphQL` with `text`;
    - `authentication.type`: `bearer`, `basic`, `apikey`, `digest`, `ntlm`, `oauth2` (`grantType` `client_credentials`/`password`, else Manual), `none`.
  - `environment` → `YaakEnvironment { name, variables }` from `data`, flattened to strings, on the workspace.
  - Other resource types (`cookie_jar`, `api_spec`, `unit_test*`, `grpc_*`, `websocket_*`) are skipped, with a count in a warning.
- **v5 structure.** `collection:` is a list of items. An item with `children` is a folder; an item with `url` is a request. Field names match v4, except `body` (`mimeType`, `text`, `params`), `parameters`, `headers` and `authentication`. `environments.data` maps to environments.

- [ ] **Step 1: Write failing tests:**
  - `v4_tree_requests_and_auth`: a workspace, 2 nested groups, 3 requests (JSON body, form, bearer) → folder nesting, bodies and auth match.
  - `v5_yaml_collection`: a YAML fixture through `parse_document` → the same shape.
  - `template_vars_are_converted`.
  - `unsupported_resources_are_counted`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement. Route `import_any`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-import): Insomnia v4 and v5`.

### Task 6: HAR import

**Files:**
- Create: `src/http_import/har.rs`
- Test: same file

**Interfaces:**
- Produces: `pub fn import_har(doc: &Value, source_name: &str) -> Result<ImportResult, String>` and `pub const MAX_HAR_ENTRIES: usize = 5_000`.
- Mapping:
  - **Containers.** One workspace `"HAR: <source_name>"`. One folder per host, in first-seen order.
  - **Requests.**
    - name: `"<METHOD> <path>"`;
    - URL: parsed with `url::Url`; the base (without query) goes to `url`, and the query pairs become param rows (enabled).
    - headers: kept, except pseudo-headers (`:`-prefixed), `host`, `content-length`, `connection`, `cookie` and `authorization`. The last two are dropped with a warning that counts them: "Dropped Cookie/Authorization headers from N requests; set auth on the collection instead".
  - **Body (`postData`).**
    - `params` → `UrlEncoded`, or `MultiPart` when `mimeType` starts with `multipart/`. A param with `fileName` → a `form_files` row `(name, "", false)`.
    - Otherwise `text` with a JSON `mimeType` → `Json`.
    - Any other text → `OtherText`.
  - **Limits.**
    - Entries whose method, URL and body text equal an earlier entry are skipped; the count is warned.
    - Entries over `MAX_HAR_ENTRIES` are skipped with a warning.
    - Non-HTTP(S) URLs (`data:`, `chrome-extension:`) are skipped.

- [ ] **Step 1: Write failing tests:**
  - `har_groups_by_host_and_splits_query`.
  - `har_drops_cookies_auth_and_pseudo_headers`.
  - `har_dedupes_identical_entries`.
  - `har_skips_data_urls`.
  - `har_caps_entries`: with a test-only cap parameter through `import_har_with_cap`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement. Route `import_any`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-import): HAR files`.

### Task 7: Export as Postman v2.1

**Files:**
- Create: `src/http_import/export_postman.rs`
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, Default)]
  pub struct ExportOptions { pub include_credentials: bool }
  pub fn to_postman_v21(ws: &HttpWorkspace, opts: ExportOptions) -> serde_json::Value;
  ```
- **Envelope.** `info { _postman_id: ws.id, name, schema: "https://schema.getpostman.com/json/collection/v2.1.0/collection.json" }`.
- **Items.** Folders become nested items with their requests. Each request item holds:
  - `method`;
  - `header [{key, value, disabled}]`;
  - `url { raw: full url with enabled params, query: [{key, value, disabled}] }`;
  - `description`.
- **Body.**
  - `Json` → `mode: raw`, `options.raw.language: json`; `Xml` → `language: xml`; `OtherText` → `language: text`;
  - `UrlEncoded` → `mode: urlencoded`;
  - `MultiPart` → `formdata`, with file rows `{type: "file", src: path}`;
  - `BinaryFile` → `mode: file`, `file.src`;
  - `GraphQL` → `mode: graphql` with `graphql.query`, `graphql.variables`.
- **Auth.** The request auth or the folder/workspace `ParentAuth` maps back with the same keys `parse_postman_auth`/`parse_postman_auth_extra` read:
  - `bearer.token`, `basic.username/password`, `apikey.key/value/in`;
  - `digest`, `oauth1`, `oauth2` (`accessToken`, `accessTokenUrl`, `clientId`, `clientSecret`, `scope`, `grant_type`), `awsv4`, `ntlm`, `jwt`;
  - `InheritParent` → no `auth` key; `NoAuth` → `{type: "noauth"}`.
- **Credentials.** With `include_credentials == false`, every secret value becomes `""`: `bearer_token`, `basic_pass`, `api_key_value`, and every field in `HttpAuthExtra::SECRET_FIELD_NAMES`. Usernames, key names and URLs stay.

- [ ] **Step 1: Write failing tests:**
  - `postman_roundtrip_keeps_structure`: a workspace with nested folders, a JSON body, form-urlencoded, multipart with a file, bearer on the workspace and basic on one request → `to_postman_v21` → `http_collection::import_postman_json(&json.to_string())`. The result has the same folder names, request names, methods, URLs, header rows, body types and auth types.
  - `export_strips_every_secret_field`: fill every secret with `"S3CR3T-<field>"` → the JSON text contains no `S3CR3T`. With `include_credentials: true`, it does.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-export): Postman v2.1`.

### Task 8: Export as OpenAPI 3

**Files:**
- Create: `src/http_import/export_openapi.rs`
- Test: same file

**Interfaces:**
- Produces: `pub fn to_openapi3(ws: &HttpWorkspace) -> serde_json::Value` and `pub(crate) fn route_of(req: &SavedRequest) -> String`. `route_of` returns `req.route`, else the URL path with `{{x}}` turned into `{x}`. A URL that does not parse gives `/` plus a warning-free fallback.
- Output:
  - **Header.** `openapi: "3.0.3"`, `info { title: ws.name, version: "1.0.0" }`.
  - **`servers`.** Distinct origins of the request URLs, in first-seen order. URLs starting with `{{` produce `{ url: "{{base_url}}" }` and are flagged in `info.description`.
  - **`paths`.**
    - `route → method → { summary: name, description, tags: [folder name], parameters, requestBody, security }`;
    - path params come from `{x}` in the route; query params from enabled `params`;
    - header params from enabled headers, excluding `authorization`, `content-type`, `accept` and `cookie`;
    - `requestBody` takes the JSON body as `example` with `schema: { type: object }`. Form bodies get properties typed as `string`.
  - **Security.** `components.securitySchemes` come from the auth types used (bearer, basic, apiKey, oauth2 with `tokenUrl`). Each operation's `security` follows its effective auth: own, else inherited.
  - **Duplicates.** Two requests with the same `(route, method)` keep the first. The second is reported through `info.x-tabular-skipped: [names]`.

- [ ] **Step 1: Write failing tests:**
  - `openapi_export_roundtrips_routes`: export, then `import_openapi3` → the same `(method, route)` set and the same tag folders.
  - `export_route_from_url_vars`: URL `{{base}}/users/{{id}}` with no route → path `/users/{id}`.
  - `duplicate_operations_are_reported`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-export): OpenAPI 3`.

### Task 9: UI wiring and docs

**Files:**
- Create: `src/window_egui/http_import_ui.rs` (jobs + dialogs)
- Modify:
  - `src/window_egui/app_impl.rs:1488-1500`: the "+" menu gets new items, and the emoji become `ICON_DOWNLOAD`;
  - `src/sidebar_collection.rs`: collection context menu :403-440; move the parse in `render_postman_import_dialog` :809 into the job too;
  - `src/window_egui/app_menu.rs`;
  - `src/window_egui/mod.rs`: field `http_import: http_import_ui::ImportUi`;
  - `tests/emoji_icon_baseline.txt`;
  - `docs/HTTP_API_REPOSITORY.md`: section "Import and export";
  - `docs/WHATS_NEW.md`; roadmap §3.2 item 2 (mark done).
- Test: `src/window_egui/http_import_ui.rs`, `app_menu` tests

**Interfaces:**
- Produces:
  ```rust
  pub(crate) fn start_import_file(t: &mut Tabular, path: PathBuf);          // baca + import_any di spawn_then
  pub(crate) fn start_import_url(t: &mut Tabular, url: String);             // GET lewat http_send::send_blocking di spawn_blocking
  pub(crate) fn start_resync(t: &mut Tabular, workspace_id: String);
  pub(crate) fn export_collection(t: &mut Tabular, workspace_id: &str, kind: ExportKind, include_credentials: bool);
  pub(crate) fn merge_imported(existing: &mut Vec<HttpWorkspace>, imported: Vec<HttpWorkspace>) -> Vec<String /*nama*/>;
  pub(crate) enum ExportKind { PostmanV21, OpenApi3 }
  ```
- `merge_imported` behaviour: an imported workspace whose name already exists gets the suffix " (2)", " (3)" and so on. It never replaces the existing one, unlike the current Postman path (`sidebar_collection.rs:822-826`), which replaces by id.
- OpenAPI imports set `openapi_source = Some(OpenApiSource { location, spec_hash, synced_at })`.
- **Menus.**
  - APIs "+" menu: "Import OpenAPI / Swagger…", "Import OpenAPI from URL…" (a small dialog with a URL field), "Import Insomnia…", "Import HAR…". The three existing import items keep their labels without emoji.
  - Collection context menu:
    - "Export as Postman v2.1…" and "Export as OpenAPI 3…". Each opens a small dialog with the check box "Include credentials (tokens, passwords, keys)", unchecked, then an `rfd` save dialog; the file is written in `spawn_then`.
    - "Re-sync from OpenAPI" (`ICON_SYNC`), shown only when `openapi_source` is set. It reads or fetches in the background. The same hash gives the toast "Already up to date". Otherwise `confirm_dialog_with` asks "Update collection from the spec?" with the `ResyncPlan::summary()` text and the action label "Update", then applies and saves.
  - Tools menu: "Import API Collection…" with key `"HTTP: Import Collection"`, which opens a file picker for json/yaml/yml/har and auto-detects the format.
- **Toasts.** Success: "Imported N requests from <format> (<name>)". Then the warnings, as many as the existing Postman path shows. Errors: "Import failed: <error>".

- [ ] **Step 1: Write failing tests:**
  - `merge_imported_never_replaces`: an existing "Pets" plus an imported "Pets" → names `["Pets", "Pets (2)"]`.
  - `import_collection_command_is_registered`, with the key added to `NEW_COMMANDS`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement and write the docs. List what each importer skips: Insomnia template tags, cookie params, HAR cookies and auth, TRACE.
- [ ] **Step 4:** → PASS. Full gates: both clippy runs, `cargo fmt --all --check`, `cargo test`, and the UI tests including the emoji ratchet.
- [ ] **Step 5:** Manual check: import a real Petstore spec (`https://petstore3.swagger.io/api/v3/openapi.json`) by URL, send one request, export as Postman, and import that file back. The request count matches.
- [ ] **Step 6:** Commit `feat(http): import OpenAPI, Insomnia and HAR; export Postman and OpenAPI`. Merge into local `main`.

## Out of scope (and why)

- **Remote `$ref` (other files or URLs).** Following them is a network or file access the user did not ask for. Bundled specs (`swagger-cli bundle`, `redocly bundle`) are the documented workaround.
- **Encrypting secrets in collection files** (`save_workspaces` writes them in plaintext today). This is a separate trust fix that affects sync and all importers. It is noted for Wave 6 / Trust Audit follow-up and not changed here.
- **YAML export.** JSON is valid OpenAPI and every tool reads it.
- **Insomnia/Bruno export, Bruno import.** Not asked for in §3.2. Bruno's `.bru` format would need its own parser.
