# Wave 7D: Automatic API Documentation (collection + examples + business flows → HTML / Markdown / PDF)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Generate readable API documentation for a project from what Tabular already holds: the project's HTTP workspace (folders, requests, descriptions, params, headers, bodies, auth type, linked tables, route source), saved example responses (Wave 7C), business flows (`business_flows.rs`) and the project's non-secret environment values. Output a single self-contained HTML file, Markdown, or PDF, from the app or from `tabular docs` in CI.

**Architecture:** Headless `src/api_docs/`:
- `model.rs` builds one `ApiDoc` (plain data, `Serialize`) from inputs passed in as data, never `&mut Tabular`;
- `redact.rs` is the only place that decides what may appear (no tokens, passwords, cookies or secret env values);
- `markdown.rs`, `html.rs` and `pdf.rs` render the same `ApiDoc`, the "one document model, several renderers" pattern of the security audit `ReportDoc` (`src/security_audit/report.rs:57`, `render_for_path` at :866).

The PDF reuses the audit's hand-written PDF writer. Task 5 lifts its generic layout primitives (`Layout`, `Op`, `Page`, the writer) out of `security_audit/pdf.rs` into `src/pdf_writer.rs` without changing audit output. UI: a window `src/window_egui/api_docs_ui.rs` (options, Preview, Export) running the build in a background job.

**Tech Stack:** Rust 2024, egui 0.36, `serde_json`, `chrono`, `egui_commonmark` (preview through the existing File Viewer Markdown view). No new dependencies.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §4 row 3: "**Dokumentasi API otomatis** (koleksi + contoh response + proses bisnis → HTML/Markdown) | Bahan sudah ada; tinggal renderer | M". Related: §3.5 item 6 plans a data dictionary "lewat `ReportDoc` milik security audit". Task 5's `pdf_writer` extraction is the shared base for that, too.

## Decisions

- **D1 Inputs:**
  - the project's workspace (`Project::http_workspace_id`, `src/project.rs:123`), or any workspace chosen in the dialog;
  - `business_flows::load_set(project_id)` (`src/business_flows.rs:230`) for flows, servers and the login hint;
  - one chosen project environment: only `EnvVar`s with `secret == false` (`src/project.rs:52`). `project::environment` is never called, because it reads secrets from the keychain (`src/project.rs:647-668`).
- **D2 Variables in URLs:** `{{name}}` is replaced by the chosen environment's non-secret value; secret or unknown variables stay as `{{name}}` and are listed in a "Variables" table with the value column showing "secret" or "not set".
- **D3 What is never printed (redaction, single function):**
  - auth values: bearer token, basic password, API key value, and every `HttpAuthExtra` secret. Only the auth *type* is printed ("Bearer token", "Basic", "API key in header `X-Api-Key`", "Inherited from folder 'Shop'");
  - header values for `Authorization`, `Proxy-Authorization`, `Cookie`, `Set-Cookie` and any name where `repo_setup::env_files::is_secret_key` is true; these print as `<redacted>`;
  - JSON body and example fields whose key is a secret key (`password`, `token`, `secret`, `api_key`, …, same predicate) become `"<redacted>"`; non-JSON bodies are scanned for `key=value` pairs with the same rule;
  - local file paths of binary/multipart file parts print only the file name.
- **D4 Order:** folders in collection order, then requests in collection order; a "Business flows" chapter lists each flow's steps linking to the endpoint anchors (`business_flows::resolve_step`, :86, with a `FolderCatalog` built from the workspace).
- **D5 PDF is included** but last among the renderers; if the `pdf_writer` extraction turns out risky for the audit report (its tests are the guard), ship HTML + Markdown and move PDF to Left for later. Open decision for the owner only if that happens.

## Global Constraints

- Branch `roadmap/wave-7d-api-docs` from `main` **after Wave 7C is merged** (needs `SavedRequest::examples`). Worktree `.worktrees/wave-0`. Never `git stash`.
- Comments in Bahasa Indonesia; UI strings and the generated document text in English. Icons `egui_icons::icons::ICON_*` (`ICON_MENU_BOOK`, `ICON_DESCRIPTION`, `ICON_DOWNLOAD`, `ICON_VISIBILITY` exist). `style::tokens`, `style::Tone`, kit widgets.
- `src/api_docs/` is headless (no `egui`, no `window_egui`) and compiles on iOS (pure data → bytes); only the UI's file dialog is `#[cfg(not(target_os = "ios"))]` (pattern `security_audit_ui.rs:1635-1663`).
- Every string from the collection that reaches HTML goes through `security_audit::report::escape_html` (:627); Markdown escapes `|` in table cells and fences code with a fence longer than any backtick run in the content.
- No I/O in render paths: loading flows and writing files happen in the background job (`Tabular::spawn_then_once`, `src/window_egui/ui_tasks.rs:77`).
- A failed export write is reported with `toasts.error`, never as success.
- Gates per task: `cargo clippy --all-targets -- -D warnings`; `rustfmt --edition 2024 <files>`; `cargo test --lib api_docs::` + task tests; Task 5 also `cargo test --lib security_audit::` (audit PDF unchanged); UI task also `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system --test no_block_on_in_ui`.

## Review Focus

1. **No secret in any output format:** a workspace whose requests carry a bearer token, a basic password, an `X-Api-Key` header, a `{"password":"hunter2"}` body and an example with `Set-Cookie`, plus an environment with a secret variable, renders HTML, Markdown and PDF that contain none of those values. Test `no_secret_reaches_any_format` (Task 2, re-run over all renderers in Task 5).
2. **Hostile text in names and descriptions** (`<script>`, `</code>`, `|` in a table cell, triple backticks in a body) cannot break out of the HTML or Markdown structure. Test `html_escapes_everything` (Task 4), `markdown_tables_and_fences_are_safe` (Task 3).
3. **Empty project:** no workspace, or a workspace with no requests, gives a short document saying "This collection has no requests yet", not an error or a blank file. Test `empty_workspace_renders_a_note` (Task 1).
4. **Large collection** (500 requests, 2 MB example bodies): example bodies are truncated in the document at `MAX_EXAMPLE_BYTES = 16_384` with "… (truncated, 2.0 MB total)", and the build runs off the UI thread. Test `examples_are_truncated` (Task 1).
5. **Non-UTF-8-safe PDF text** (CJK names, emoji in descriptions) never panics the PDF writer; unsupported characters become `?` as in the audit (`to_win_ansi`, `security_audit/pdf.rs:146`). Test `pdf_handles_any_script` (Task 5).

---

### Task 1: Document model

**Files:**
- Create: `src/api_docs/mod.rs`, `src/api_docs/model.rs`
- Modify: `src/lib.rs` (`pub mod api_docs;` near `pub mod agent;`)

**Interfaces:**
```rust
pub const MAX_EXAMPLE_BYTES: usize = 16_384;
#[derive(Debug, Clone, Serialize)]
pub struct ApiDoc {
    pub title: String,             // "<project> API"
    pub generated_at: String,      // RFC 3339
    pub environment: Option<String>,
    pub summary: String,           // BusinessFlowSet::summary, boleh kosong
    pub servers: Vec<DocServer>,   // dari FlowServer + base URL folder
    pub variables: Vec<DocVar>,
    pub sections: Vec<DocSection>, // satu per folder (rekursif diratakan dengan path "A / B")
    pub flows: Vec<DocFlow>,
    pub endpoint_count: usize,
}
pub struct DocServer { pub name: String, pub base_url: String }
pub struct DocVar { pub name: String, pub value: DocVarValue }
pub enum DocVarValue { Value(String), Secret, NotSet }
pub struct DocSection { pub path: String, pub description: String, pub endpoints: Vec<DocEndpoint> }
pub struct DocEndpoint {
    pub anchor: String,            // "get-users-id", unik dalam dokumen
    pub method: String, pub path: String, pub name: String, pub description: String,
    pub url: String,               // setelah substitusi D2
    pub auth: String,              // deskripsi jenis auth (D3)
    pub params: Vec<(String, String)>, pub headers: Vec<(String, String)>,
    pub body: Option<DocBody>,
    pub examples: Vec<DocExample>,
    pub tables: Vec<String>, pub source: Option<String>,
    pub flows: Vec<String>,        // judul alur yang memakai endpoint ini
}
pub struct DocBody { pub kind: String /* "JSON", "Form", "Multipart", "Binary", "Text" */, pub content: String, pub language: &'static str }
pub struct DocExample { pub name: String, pub status: u16, pub content_type: Option<String>, pub body: String, pub truncated_from: Option<usize> }
pub struct DocFlow { pub title: String, pub why: String, pub steps: Vec<DocFlowStep> }
pub struct DocFlowStep { pub method: String, pub path: String, pub purpose: String, pub anchor: Option<String> }
pub struct DocInputs<'a> { pub project_name: &'a str, pub workspace: Option<&'a HttpWorkspace>, pub flows: Option<&'a BusinessFlowSet>, pub env: Option<&'a ProjectEnv>, pub now: chrono::DateTime<chrono::Utc> }
pub fn build(inp: &DocInputs) -> ApiDoc;  // redaksi diterapkan di sini lewat redact.rs (Task 2)
pub fn anchor_for(method: &str, path: &str, taken: &mut std::collections::HashSet<String>) -> String;
```
- Path per request: same rule as the mock (`route` else `http_collection::extract_endpoint_url`, then `repo_endpoints::normalize_route`). Auth inheritance through `http_collection::resolve_parent_auth_source` (:389) so "Inherited from folder X" names the real source.

- [ ] **Step 1: Write failing tests:** `builds_sections_in_collection_order` (workspace with root requests and a nested folder → sections `""`, `"Orders"`, `"Orders / Refunds"`), `anchors_are_unique` (two `GET /users/{id}` → `get-users-id`, `get-users-id-2`), `flows_link_to_anchors`, `empty_workspace_renders_a_note` (no workspace → `sections.is_empty()`, `endpoint_count == 0`; the renderers print the note, asserted in Tasks 3-4), `examples_are_truncated`.
- [ ] **Step 2:** `cargo test --lib api_docs::model` → FAIL. **Step 3:** Implement (redaction calls are stubs returning input until Task 2; Task 2's tests drive them). **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(api-docs): document model from collection, examples and business flows`.

### Task 2: Redaction

**Files:**
- Create: `src/api_docs/redact.rs`
- Modify: `src/api_docs/model.rs` (call sites)

**Interfaces:**
```rust
pub const REDACTED: &str = "<redacted>";
pub fn auth_label(req: &SavedRequest, workspaces: &[HttpWorkspace]) -> String;
pub fn header_value(name: &str, value: &str) -> String;
pub fn body(text: &str) -> String;          // JSON: ganti nilai kunci rahasia (rekursif); bukan JSON: pola key=value / "key": "value"
pub fn url(raw: &str, vars: &[(String, String)]) -> String; // substitusi D2; userinfo `user:pass@` di URL → `user:<redacted>@`
pub fn file_name_only(p: &std::path::Path) -> String;
```
- The secret-key predicate is `crate::repo_setup::env_files::is_secret_key` (`src/repo_setup/env_files.rs:225`), plus value check `is_secret` (:207) for URLs with userinfo.

- [ ] **Step 1: Write failing tests:** `no_secret_reaches_any_format` (model level: serialize `ApiDoc` to JSON and assert none of `hunter2`, the token, the API key value, the cookie value, the secret env value appear; Task 5 extends it to all renderers), `json_body_keys_redacted_recursively` (`{"user":{"password":"x","name":"a"}}` → password redacted, name kept), `url_userinfo_redacted`, `auth_label_names_inherited_source`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(api-docs): single redaction layer for docs output`.

### Task 3: Markdown renderer

**Files:**
- Create: `src/api_docs/markdown.rs`

**Interfaces:**
- `pub fn to_markdown(doc: &ApiDoc) -> String`. Structure (exact headings): `# {title}`, a metadata line `Generated {date} · Environment: {env or "none"} · {n} endpoints`, `## Servers` (table), `## Variables` (table, values per D2), `## Business flows` (numbered steps, each `[METHOD path](#anchor)`), then `## {section path or "General"}` with `### {METHOD} {path}` + `<a id="{anchor}"></a>`, description, `**Auth:**`, tables for params and headers, `**Request body ({kind})**` fenced block with language, `**Examples**` one fenced block per example headed `{status} {name}`, `**Tables:**`, `**Source:**`. Empty sections are omitted; empty doc prints "This collection has no requests yet."
- `pub(crate) fn fence_for(content: &str) -> String` returns a backtick fence one longer than the longest backtick run (minimum 3).

- [ ] **Step 1: Write failing tests:** `markdown_structure` (headings present in order for a 2-endpoint doc), `markdown_tables_and_fences_are_safe` (`|` in a header value becomes `\|`; a body containing ```` ``` ```` is fenced with ```` ```` ````), `empty_doc_note`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(api-docs): Markdown renderer`.

### Task 4: HTML renderer (single self-contained file)

**Files:**
- Create: `src/api_docs/html.rs`

**Interfaces:**
- `pub fn to_html(doc: &ApiDoc) -> String`: one file, inline CSS only, **no JavaScript and no external resources** (works offline, safe to attach to a ticket). Left table of contents (sections and endpoints with method badges), content on the right, `@media print` stacks them. Method badge colours: GET `#2e7d32`, POST `#1565c0`, PUT `#ef6c00`, PATCH `#6a1b9a`, DELETE `#c62828`, other `#546e7a`. Light theme plus `@media (prefers-color-scheme: dark)`.
- Every dynamic string through `security_audit::report::escape_html`; anchors are generated by `anchor_for` (ASCII `[a-z0-9-]` only) so they are safe in `id`/`href`.

- [ ] **Step 1: Write failing tests:** `html_escapes_everything` (request name `<script>alert(1)</script>` and description `"><img src=x onerror=1>` appear only escaped; the output contains no `<script`), `html_is_self_contained` (no `src="http`, no `href="http` except links that came from descriptions, which are escaped text not tags; no `<link`), `html_toc_links_every_endpoint`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(api-docs): self-contained HTML renderer`.

### Task 5: Shared PDF writer and the PDF renderer

**Files:**
- Create: `src/pdf_writer.rs` (moved from `src/security_audit/pdf.rs`: `Font` :19, `PAGE`/`MARGIN` :36-37, `char_width`/`text_width`/`wrap`/`to_win_ansi`/`pdf_string` :74-187, `Op`/`Page` :192-223, `Layout` and its generic methods :269-482 (`new`, `ops`, `new_page`, `remaining`, `ensure`, `text`, `rect`, `line`, `paragraph`, `body`, `gap`, `bullets`, `subheading`, `heading`, `table`), `content_stream`/`deflate` :991-1045, and the object/xref writer from `render_with` :1050 as `pub(crate) fn write_document(pages: &[Page], meta: &DocMeta, compress: bool) -> Vec<u8>` with `pub struct DocMeta { pub title: String, pub created: String }` (page header/footer text stays in each document's own layout code))
- Modify: `src/security_audit/pdf.rs` (keeps only audit-specific code: colours by severity/verdict, `finding`, `cover`, `executive_summary`, `layout(doc)`; `render_with` becomes `pdf_writer::write_document(&layout(doc), &meta, compress)`; existing `pub` names stay re-exported from `security_audit::pdf` so callers do not change)
- Create: `src/api_docs/pdf.rs`
- Modify: `src/lib.rs` (`pub mod pdf_writer;`)

**Interfaces:**
- `pub fn render(doc: &ApiDoc) -> Vec<u8>` in `api_docs/pdf.rs`: cover (title, date, environment, endpoint count), then per section `heading`, per endpoint `subheading` "{METHOD} {path}", `paragraph`s, `table` for params/headers, Courier blocks for bodies/examples (wrapped at page width, max 60 lines per example then "… (truncated)").
- `pub fn render_for_path(path: &str, doc: &ApiDoc) -> Vec<u8>` in `api_docs/mod.rs`: `.pdf` → PDF, `.md`/`.markdown` → Markdown, `.json` → `serde_json::to_string_pretty`, else HTML (same rule as `security_audit::report::render_for_path`).

- [ ] **Step 1: Write failing tests:**
  - Before moving anything, add `audit_pdf_bytes_unchanged` in `security_audit/pdf.rs` tests: take `render_with(&empty_doc(), false)` and a 12-finding doc (helper `empty_doc` at `security_audit/pdf.rs:1200`), remove the `/CreationDate (D:…Z)` value (the writer stamps `chrono::Utc::now()` at :1090), and assert the SHA-256 (`sha2::Sha256`) equals a constant recorded from the current code. `DocMeta` gets `pub created: String` so the writer stays the only place that stamps the date.
  - `api_pdf_opens_and_paginates` (starts with `%PDF-1.4`, `/Count` ≥ 2 for a 40-endpoint doc, ends with `%%EOF`), `pdf_handles_any_script`, and extend `no_secret_reaches_any_format` over `render_for_path` for `.md`, `.html`, `.json` and the decompressed `.pdf` content stream (use `render_with(.., false)` equivalent `api_docs::pdf::render_uncompressed` behind `#[cfg(test)]`).
- [ ] **Step 2:** → the new api tests FAIL; `audit_pdf_bytes_unchanged` PASSES (baseline).
- [ ] **Step 3:** Move the primitives, then implement the API PDF.
- [ ] **Step 4:** → all PASS, including every existing `security_audit::` test and `audit_pdf_bytes_unchanged`.
- [ ] **Step 5:** Commit `refactor(pdf): shared PDF writer; feat(api-docs): PDF renderer` (two commits: move first with tests green, then the API renderer).

### Task 6: API Documentation window (preview and export)

**Files:**
- Create: `src/window_egui/api_docs_ui.rs`
- Modify: `src/window_egui/mod.rs`; `src/window_egui/app_impl.rs` (field `pub api_docs: api_docs_ui::ApiDocsUi`; call `api_docs_ui::render(self, ctx)` next to `trail_ui::render` at `app_impl.rs:~5503`)
- Modify: `src/window_egui/app_menu.rs` (Project menu after "Security Audit": `Item("API Documentation…", "Project: API Documentation", None)`; palette `("Project: API Documentation", "Generate HTML, Markdown or PDF documentation from the project's API collection")`; handler opens the window)
- Modify: `src/sidebar_collection.rs:404-440` (workspace context menu "Generate Documentation…" opening the window with that workspace)

**Interfaces:**
```rust
#[derive(Default)]
pub struct ApiDocsUi { pub open: bool, pub project_id: Option<String>, pub workspace_id: Option<String>, pub env: Option<String>, pub include_flows: bool /* default true */, pub include_examples: bool /* default true */, pub(crate) last_output: Option<std::path::PathBuf> }
pub fn open(t: &mut Tabular, workspace_id: Option<&str>);
pub fn render(t: &mut Tabular, ctx: &egui::Context);
```
- Window (`style::render_modal_card` pattern): project and workspace pickers, environment combo (project envs; "None"), the two checkboxes, a note "Tokens, passwords, cookies and secret variables are never included." (`Tone::Info`), buttons "Preview" and "Export…".
- Preview: background job builds the doc (flows loaded inside the job with `business_flows::load_set`), writes Markdown to `<data dir>/api_docs/<project id or workspace id>.md`, then `file_viewer_ui::open_path` (`src/window_egui/file_viewer_ui.rs:292`) shows it with the existing Markdown view.
- Export (desktop): `rfd::FileDialog` with filters HTML (first, default `"{project} API - {date}.html"`), Markdown, PDF, JSON; write in the job via `api_docs::render_for_path`; success toast with an "Open" action through the File Viewer (HTML opens with `url_opener`).
- `DocInputs` are cloned out of `Tabular` before spawning (workspace from `t.yaak_workspaces`, project env by name); the job never touches `Tabular`.

- [ ] **Step 1: Write failing tests:** `api_docs_command_is_handled` (app_menu tests), `open_prefers_project_workspace` (isolated `Tabular` with a project whose `http_workspace_id` is set → `open(t, None)` selects it), `inputs_are_snapshotted` (a helper `pub(crate) fn snapshot_inputs(t: &Tabular, ui: &ApiDocsUi) -> Option<OwnedDocInputs>` returns cloned data; changing `t.yaak_workspaces` afterwards does not change the snapshot).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS; UI gates; visual check of the window, the Markdown preview, and an exported HTML opened in a browser.
- [ ] **Step 5:** Commit `feat(ui): API documentation window with preview and export`.

### Task 7: `tabular docs` and documentation

**Files:**
- Create: `src/api_docs/cli.rs`
- Modify: `src/agent/cli.rs:57-95` (`Some("docs") => { init_headless_data_dir(); Some(crate::api_docs::cli::run(&args[1..])) }`) and `USAGE` (`tabular docs <project> [--workspace <w>] [--env <e>] --out api.html|api.md|api.pdf|api.json`)
- Modify: `docs/HTTP_API_REPOSITORY.md` (section "API documentation": inputs, redaction rules D3, formats, CLI), `docs/PLATFORM_INTEGRATION.md` (CLI list), `docs/USER_GUIDE.md`, `docs/WHATS_NEW.md`, `AGENTS.md` Layout row ("API docs | `src/api_docs/` (headless: model, redact, markdown, html, pdf, CLI), `src/pdf_writer.rs` (shared with Security Audit), `src/window_egui/api_docs_ui.rs` | Project collection + examples + business flows → HTML/Markdown/PDF/JSON; secrets never printed (`redact.rs`); `tabular docs`")

**Interfaces:**
- `pub fn run(args: &[String]) -> Result<(), String>` and `pub(crate) fn parse_args(args: &[String]) -> Result<DocsCliArgs, String>`; missing `--out` → `Err` with usage; unknown project → `Err("No project named '<x>'")`. Prints `Wrote <path> (<n> endpoints)`.

- [ ] **Step 1: Write failing tests:** `parse_args_requires_out`, `cli_writes_markdown` (temp `TABULAR_DATA_DIR` fixture with one project + workspace saved through `project::save` and `http_collection::save_workspaces`, run, file starts with `# `).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement and write the docs. **Step 4:** → PASS; full gates (both clippy runs, `cargo fmt --all --check`, `cargo test`).
- [ ] **Step 5:** Commit `feat(api-docs): tabular docs command and documentation`. Mark roadmap §4 row 3 `*Selesai (Wave 7D).*` and note in §3.5 item 6 that `src/pdf_writer.rs` is available for the data dictionary.

## Left for later

- OpenAPI 3 export of the same model (belongs to Wave 2 item 2 "ekspor koleksi"; `ApiDoc` already holds what it needs except schemas).
- JSON Schema inferred from examples, shown per endpoint.
- Publishing (static site upload, share link through the sync server).
- Data dictionary (§3.5 item 6) on the same `pdf_writer`.
