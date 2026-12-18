# Wave 5F: Data Dictionary (Schema Document to Markdown, HTML and PDF)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** From an open database diagram, produce a schema document: every table with its comment, groups, columns (type, key, nullability, reference), incoming and outgoing relations, sticky notes, API endpoints that use it, plus the relation list and the business processes (flow cards). Save it as Markdown, HTML or PDF; it opens in the File Viewer afterwards.

**Architecture:**
- Same pipeline as the Security Audit report (ADR 0015): **one document model, several renderers**. `security_audit::report::ReportDoc` (`src/security_audit/report.rs:57`) is audit-specific (verdict, severity counts, findings), so the dictionary gets its own `DictionaryDoc` built from plain data, and reuses the shared pieces: `report::escape_html` (report.rs:627), the "extension picks the format" rule of `report::render_for_path` (:866), and the generic PDF writer `src/pdf_doc.rs` (`Layout` headings/bullets/tables, `decorate`, `write_pdf`) that Wave 5E Task 1 extracts from `security_audit/pdf.rs`.
- Headless module `src/data_dictionary.rs` (build + Markdown + HTML + PDF). It takes `&DiagramState` (plain data, already in memory; no database call). The app only picks the path and runs the job in the background.
- Sources inside `DiagramState` (`src/models/structs.rs:963`): `nodes` (columns, `column_meta`, `foreign_keys`), `table_comments` (:1002, filled by schema sync), `groups`, `virtual_relations` (origin Inferred/Manual/Imported), `notes` (`NoteAnchor::Table|Group`, :1562), `endpoint_links`, `flow_cards` (title via `diagram_mermaid::flow_title`, :934; steps `FlowStep { kind, title, detail, .. }`, :1421).

**Tech Stack:** Rust 2024, serde, `flate2` via `pdf_doc`, `rfd`. Icon verified: `ICON_DESCRIPTION`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.5 item 6 ("Data dictionary: dokumen skema (tabel, kolom, relasi, catatan, proses bisnis) ke Markdown/HTML/PDF lewat `ReportDoc` milik security audit"); gap §2.4 row 7.

**Depends on:** Wave 5E Task 1 (`src/pdf_doc.rs`). Without it, do 5E Task 1 first; it is independent of the rest of 5E. Optional: Wave 5E Task 2 (`diagram_export::diagram_png`) for the "Include diagram image" option; Wave 5A for the Diagram menu.

## Global Constraints

- Comments in Bahasa Indonesia; document text and UI strings English; icons from `egui_icons::icons::ICON_*`.
- `data_dictionary` is headless: no `Ui`, no `window_egui`, no database or network access.
- The document never contains connection secrets: only the connection *name* and database name (never `ConnectionConfig` fields such as host, user or password).
- Output is deterministic for the same diagram except the generated-at date (tables, groups, relations, processes sorted by name), so documents diff cleanly in git.
- Files written with `diagram_view::write_atomic`; failure → `toasts.error`, never reported as success.
- Rendering runs in `spawn_then` + `spawn_blocking`; no `block_on`.
- Every user-facing action has a Diagram menu entry; clippy/fmt clean.

## Review Focus

1. **User text cannot break the HTML.** Table comments, note bodies and column names containing `<script>`, quotes or `&` are escaped in HTML; in Markdown, `|` and newlines inside table cells are escaped so the table stays one row. Tests: `html_escapes_user_text`, `markdown_table_cells_escape_pipes_and_newlines` (Task 2).
2. **Non-Latin text in the PDF does not crash or vanish silently.** The standard PDF fonts only cover WinAnsi; `to_win_ansi` (pdf.rs:146) replaces unsupported characters. A note in Chinese renders as `?` characters and the document notes "Some characters cannot be shown in PDF; use HTML or Markdown". Test: `pdf_with_non_latin_text_renders_and_warns` (Task 3).
3. **Big schemas paginate instead of overflowing.** 500 tables × 40 columns produce a multi-page PDF where no text op lies outside the page box (same check as `layout_keeps_text_inside_the_page`, pdf.rs:1296). Test: `large_schema_pdf_stays_inside_pages` (Task 3).
4. **Linked-database tables and subset tabs.** Tables of linked databases (`diagram_links::is_linked_id`) are left out (they belong to their own diagram); from a subset tab (`scoped_to`), the dictionary covers only the tables shown and says so in the subtitle. Tests: `linked_tables_are_excluded`, `subset_is_labelled` (Task 1).
5. **Hidden columns are still documented.** Wave 5C hides columns in the view only; the dictionary lists all of them. Test: `hidden_columns_are_documented` (Task 1).

---

### Task 1: Dictionary model and builder

**Files:**
- Create: `src/data_dictionary.rs` (`pub mod data_dictionary;` in `src/lib.rs` after `pub mod data_checks;` :36)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default, Serialize)]
  pub struct DictionaryDoc {
      pub title: String,            // "Data dictionary: {database}"
      pub subtitle: String,         // koneksi + database, atau "Subset: {table} and related tables"
      pub generated_at: String,     // tanggal panjang, mis. "18 December 2026"
      pub counts: DictionaryCounts, // tables, columns, relations, groups, processes, notes
      pub groups: Vec<GroupEntry>,
      pub tables: Vec<TableEntry>,
      pub relations: Vec<RelationEntry>,
      pub processes: Vec<ProcessEntry>,
      pub warnings: Vec<String>,    // diisi renderer PDF (lihat Task 3)
  }
  pub struct DictionaryCounts { pub tables: usize, pub columns: usize, pub relations: usize, pub groups: usize, pub processes: usize, pub notes: usize }
  pub struct GroupEntry { pub title: String, pub tables: Vec<String>, pub notes: Vec<NoteEntry> }
  pub struct TableEntry {
      pub name: String, pub comment: Option<String>, pub groups: Vec<String>,
      pub columns: Vec<ColumnEntry>, pub references: Vec<String>, pub referenced_by: Vec<String>,
      pub notes: Vec<NoteEntry>, pub endpoints: Vec<String>, pub not_in_database: bool,
  }
  pub struct ColumnEntry { pub name: String, pub type_name: String, pub key: String /* "PK", "FK", "PK, FK", "" */, pub nullable: Option<bool>, pub references: Option<String> /* "users.id" */ }
  pub struct RelationEntry { pub child: String, pub child_column: String, pub parent: String, pub parent_column: String, pub kind: String /* "Foreign key", "Inferred", "Manual", "Imported" */ }
  pub struct NoteEntry { pub title: String, pub body: String }
  pub struct ProcessEntry { pub title: String, pub summary: String, pub steps: Vec<String> /* "1. {title}: {detail}" */ }
  pub struct DictionaryOptions { pub connection_name: Option<String>, pub database: Option<String> }
  pub fn build(state: &DiagramState, opts: &DictionaryOptions, today: chrono::NaiveDate) -> DictionaryDoc;
  ```
  (`#[derive(Clone, Debug, Default, Serialize)]` on every struct; JSON output is not exposed in the UI but keeps a `to_json` door open like `report::to_json`.)
- Rules: `references` / `referenced_by` = "table.column → table.column" lines from FKs and virtual relations; `nullable` from `column_meta` (None when absent); `not_in_database` = `node.detached`; endpoints = `"{METHOD} {path}"` from `endpoint_links` where `table == node.id`; notes ordered by `created_at`.
- [ ] **Step 1: Write failing tests:** `tables_sorted_with_columns_and_keys`, `references_both_directions_from_fk_and_virtual`, `notes_attach_to_tables_and_groups`, `processes_use_flow_title_and_steps`, `table_comment_and_endpoints_included`, `linked_tables_are_excluded`, `subset_is_labelled`, `hidden_columns_are_documented` (node with `hidden_columns`/`keys_only` set when 5C is merged; before that, the test sets nothing and only checks all `columns` are listed), `counts_match_entries`.
- [ ] **Step 2:** `cargo test --lib data_dictionary` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dictionary): data dictionary model built from the diagram`.

### Task 2: Markdown and HTML

**Files:**
- Modify: `src/data_dictionary.rs`
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  pub fn to_markdown(doc: &DictionaryDoc) -> String;
  /// HTML mandiri (CSS inline, tanpa skrip), daftar isi dengan anchor per tabel.
  pub fn to_html(doc: &DictionaryDoc, diagram_png: Option<&[u8]>) -> String;
  ```
- Markdown layout: `# {title}`, subtitle and date, summary list, `## Contents` (links `[name](#table-name)`), `## Groups`, `## Tables` → `### {name}` + comment + "Groups: …" + column table (`| Column | Type | Key | Null | References |`) + "References" / "Referenced by" lists + "API endpoints" + notes as `> **{title}**` blockquotes with the body lines quoted, `## Relations` table, `## Business processes` (`### {title}`, summary, numbered steps). Escape `|` as `\|` and replace newlines in cells with `<br>`.
- HTML: same sections; text through `crate::security_audit::report::escape_html`; note bodies in `<div class="note">` with `white-space: pre-wrap` (no Markdown rendering, no raw HTML); anchors `id="table-{slug}"` (slug: lowercase, non-alphanumerics → `-`; a repeated slug gets `-2`, `-3`, … in table order); optional diagram image as `<img src="data:image/png;base64,…">` (`base64 0.23`, `Cargo.toml:179`, `base64::engine::general_purpose::STANDARD`).
- [ ] **Step 1: Write failing tests:** `markdown_has_sections_and_column_table`, `markdown_table_cells_escape_pipes_and_newlines`, `html_escapes_user_text`, `html_anchors_are_unique_for_similar_names` (`order-items` vs `order_items` get distinct anchors), `html_embeds_image_when_given`.
- [ ] **Step 2:** `cargo test --lib data_dictionary` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dictionary): Markdown and HTML output`.

### Task 3: PDF

**Files:**
- Modify: `src/data_dictionary.rs`
- Test: same file

**Interfaces:**
- Consumes: `crate::pdf_doc::{Layout, Page, PdfImage, decorate, write_pdf, to_win_ansi}` (Wave 5E Task 1).
- Produces:
  ```rust
  pub fn to_pdf(doc: &DictionaryDoc, diagram: Option<&PdfImage>) -> Vec<u8>;
  /// Isi berkas menurut ekstensi: .pdf, .md/.markdown, selain itu HTML (pola report::render_for_path).
  pub fn render_for_path(path: &str, doc: &DictionaryDoc, diagram_png: Option<&[u8]>, diagram_rgb: Option<&PdfImage>) -> Vec<u8>;
  ```
- Layout: page 1 title (`Layout::heading`), subtitle and date (`body`), summary `bullets`; optional diagram page (A4, image scaled to fit the content box keeping its aspect ratio, drawn with `Op::Image`); `heading("Tables", true)`; per table `subheading(name)`, comment `body`, column `table(&[140.0, 110.0, 50.0, 40.0, 143.0], &["Column", "Type", "Key", "Null", "References"], rows)` (widths sum to the A4 content width 483 pt), references and notes as `bullets`; then Relations table and Business processes. `decorate(&mut pages, &doc.title, &doc.generated_at, "Generated by Tabular")`.
- When any text contains characters outside WinAnsi (`to_win_ansi` would substitute), add the warning sentence to the summary page.
- [ ] **Step 1: Write failing tests:** `pdf_has_valid_skeleton` (starts with `%PDF-1.4`, ends with `%%EOF`, `/Count` ≥ 1), `large_schema_pdf_stays_inside_pages` (inspect `Page.ops` through a `pub(crate) fn layout(doc) -> Vec<Page>` like pdf.rs:851), `pdf_with_non_latin_text_renders_and_warns`, `render_for_path_picks_the_format`.
- [ ] **Step 2:** `cargo test --lib data_dictionary` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dictionary): PDF output`.

### Task 4: Export from the diagram (UI and job)

**Files:**
- Modify: `src/diagram_view.rs`: `DiagramAction::ExportDataDictionary` (:67); Export menu (:3979) item "Data dictionary (.md / .html / .pdf)…" with `ICON_DESCRIPTION`
- Modify: `src/diagram_commands.rs`: `ExportDataDictionary` → `Applied::App(..)`
- Modify: `src/window_egui/diagram.rs` `handle_diagram_action` (:235): `rfd::FileDialog` with filters PDF / HTML / Markdown and default name `"{database} data dictionary.pdf"`; options from the tab (connection *name* via `self.connections` lookup by `conn_id`, database name, subset from `state.scoped_to`); job: `spawn_then_once("data-dictionary:{path}", spawn_blocking(build + optional diagram PNG/PDF image via diagram_export (5E Task 2) + render_for_path + write_atomic), |t, res| …)`; on success toast "Data dictionary saved to {path}" and `file_viewer_ui::open_path(t, &path)` (`src/window_egui/file_viewer_ui.rs:292`); on error `toasts.error`.
  - "Include diagram image" is on when `crate::diagram_export` exists (5E merged); otherwise the job passes `None` — no UI toggle in this wave (open decision).
  - Subset tabs are allowed (read-only export): do not add this action to `modifies_source`.
- Modify: `src/window_egui/app_menu.rs`: Diagram menu "Data Dictionary…"; also Project menu entry "Data Dictionary…" with the same key so it is discoverable next to "Database Diagram" (labels must stay unique per menu only).
- Test: `src/window_egui/diagram.rs` tests, `src/window_egui/app_menu.rs`

- [ ] **Step 1: Write failing tests:** `dictionary_job_writes_markdown` (call the job body `fn data_dictionary_job(state, opts, path, today) -> Result<(), String>` with a temp `.md` path → file contains `# Data dictionary`), `dictionary_job_reports_write_failure` (path inside a non-existent directory → `Err`), `dictionary_options_never_include_secrets` (build options from a `ConnectionConfig` with a password → serialized `DictionaryDoc` JSON contains neither host nor password), key in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib -- dictionary_ app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; glyph and `no_block_on_in_ui` tests PASS.
- [ ] **Step 5:** Commit `feat(dictionary): export the data dictionary from a diagram`.

### Task 5: Docs

**Files:** `docs/USER_GUIDE.md` (Data dictionary section: what is included, formats, the WinAnsi limit of PDF), `docs/WHATS_NEW.md`, `AGENTS.md` layout table row ("Data dictionary | `src/data_dictionary.rs` (headless) | Built from the open diagram; Markdown/HTML/PDF through `src/pdf_doc.rs`; Diagram > Data Dictionary…"), roadmap §3.5 item 6 note (and mark §3.5 done when 5A-5F are merged).

- [ ] **Step 1:** Write.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(dictionary): data dictionary`.
