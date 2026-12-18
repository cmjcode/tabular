# Wave 5E: Diagram Export (PNG, PDF, DBML) and Import (DBML, SQL DDL)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Export a diagram as PNG, PDF and DBML, and import tables and relations from DBML and from SQL DDL (`CREATE TABLE` / `ALTER TABLE … ADD CONSTRAINT … FOREIGN KEY`), next to the existing JSON, SVG and Mermaid entries in the diagram toolbar's Import/Export menus (`src/diagram_view.rs:3952-4021`).

**Architecture:**
- **One drawing, three formats.** PNG and PDF are rendered from the existing SVG writer (`diagram_svg::diagram_to_svg`, `src/diagram_svg.rs:216`) with the `resvg` already in `Cargo.toml:41` (`resvg 0.45`, re-exports `tiny_skia`) through the File Viewer helpers `file_viewer::decode::{parse_svg, rasterize_svg}` (`src/file_viewer/decode.rs:123/:148`, capped at `MAX_RASTER_SIDE = 8192`, `src/file_viewer/mod.rs:19`). PNG is encoded with `image 0.25` (`Cargo.toml:39`, same call as decode.rs:257). No new crate.
- **PDF reuses the Security Audit PDF writer.** `src/security_audit/pdf.rs` is a self-written PDF 1.4 writer (standard fonts, Flate streams, xref). Task 1 moves its generic half (fonts and metrics, `wrap`, `Op`, `Page`, the `Layout` helpers `heading/subheading/body/bullets/table`, and the object/xref writer in `render_with` :1050-1135) into `src/pdf_doc.rs`, adds an image operator, and leaves the audit-specific layout (cover, findings, severity colours) in `security_audit/pdf.rs`. Wave 5F (data dictionary) uses the same module. A diagram PDF is one page sized to the diagram with the raster as an image XObject (vector PDF is an open decision, see the report).
- **DBML and DDL go through `ErModel`.** `diagram_mermaid::ErModel` (`src/diagram_mermaid.rs:56`) already models entities, columns, groups and relations, has `from_diagram` (:85) for export and `merge_into_state` (:745) for import (new tables are `detached`, relations become `VirtualRelation { origin: Imported }`, existing tables keep their position). New parsers only produce `ParsedEr { model, warnings }` (:70).
- Heavy work (raster, PDF) runs off the UI thread: the canvas returns `DiagramAction::ExportImage`, the app picks the file and runs the render in `spawn_then` + `tokio::task::spawn_blocking` (pattern `src/window_egui/project_home_ui.rs:112-135`). Text formats (DBML) stay inline like the existing Mermaid export (diagram_view.rs:137).

**Tech Stack:** Rust 2024, `resvg 0.45`, `image 0.25`, `flate2` (already used by pdf.rs:1039), `sqlparser 0.62` (`Cargo.toml:70`; used ungated by `src/connection/sql.rs` and `src/query_diagram/parse.rs`), `rfd`. Icons verified: `ICON_IMAGE`, `ICON_PICTURE_AS_PDF`, `ICON_SCHEMA`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.5 item 5 ("Ekspor PNG, PDF, DBML; impor DBML dan SQL DDL"); gap §2.4 row 5 (`src/diagram_svg.rs`, `src/diagram_mermaid.rs`).

**Depends on:** Wave 5A (Diagram menu, commands; imports are undoable because `merge_into_state` sets `save_requested`). Wave 5C makes SVG honour crow's foot and hidden columns, so PNG/PDF follow automatically when 5C is merged. `DiagramState::engine` from Wave 5D picks the SQL dialect for DDL import; without 5D, use `GenericDialect` first.

## Global Constraints

- Comments in Bahasa Indonesia; UI strings English; icons from `egui_icons::icons::ICON_*`; glyph test after adding icons.
- `pdf_doc`, `diagram_export`, `diagram_dbml`, `diagram_ddl_import` are headless (no `Ui`, no `window_egui`).
- Files are written with `diagram_view::write_atomic` (:118); a failed write is reported with `toasts.error`, never as success.
- Imports never execute SQL: DDL is parsed, not run.
- Parsers never panic on user input and never fail the whole import for one bad line/statement: they skip it and add a warning (same contract as `parse_mermaid_er`, diagram_mermaid.rs:448, documented at :10-12).
- Inputs larger than 20 MB are refused with an error toast ("File is larger than 20 MB") before parsing.
- Every user-facing action has a Diagram menu entry; clippy/fmt clean; `tests/no_block_on_in_ui.rs` green.

## Review Focus

1. **Huge diagrams do not freeze or crash the export.** A 2,000-table diagram exported as PNG is scaled down to fit 8192 px (via `clamp_scale`) and rendered off the UI thread; the toast says the image was scaled. Test: `png_of_huge_diagram_is_clamped` (Task 2).
2. **The audit PDF is byte-for-byte the same layout after the refactor.** All existing `security_audit::pdf` tests (`pdf_has_a_valid_skeleton`, `pdf_opens_and_paginates`, `layout_keeps_text_inside_the_page`, …, pdf.rs:1211-1330) pass unchanged; plus a golden check that `render_with(doc, false)` equals the pre-refactor output for `sample_doc(3)`. Test: `audit_pdf_unchanged_after_extraction` (Task 1).
3. **Real-world DDL dumps import.** A `pg_dump --schema-only` style file with `SET`, `CREATE SEQUENCE`, `CREATE INDEX`, comments, quoted identifiers and `ALTER TABLE ONLY … ADD CONSTRAINT … FOREIGN KEY` yields the tables and FKs and lists the skipped statements as warnings. Test: `pg_dump_style_schema_imports` (Task 6).
4. **DBML from dbdiagram.io imports.** Aliases (`Table users as U`), schema-qualified names, `Ref` long form, inline `ref: >`, `Enum`, `Project`, `Note`, `indexes { }` blocks and `TableGroup`. Test: `dbdiagram_io_sample_imports` (Task 5).
5. **Export → import round trip keeps the schema.** `to_dbml(from_diagram(s))` parsed back gives the same entities, columns (name, type, pk, nullable) and relations. Test: `dbml_round_trip` (Task 5).

---

### Task 1: Extract the generic PDF writer (`src/pdf_doc.rs`)

**Files:**
- Create: `src/pdf_doc.rs` (`pub mod pdf_doc;` in `src/lib.rs`)
- Modify: `src/security_audit/pdf.rs` (keep `pub use crate::pdf_doc::{Font, text_width, wrap, to_win_ansi};` so `report.rs` and tests compile unchanged)
- Test: `src/pdf_doc.rs`, existing `src/security_audit/pdf.rs` tests

**Interfaces:**
- Produces (moved from pdf.rs, now `pub(crate)` unless noted):
  ```rust
  pub enum Font { Regular, Bold, Mono }                         // pdf.rs:18
  pub fn text_width(text: &str, font: Font, size: f32) -> f32;  // :92
  pub fn wrap(text: &str, font: Font, size: f32, max_width: f32) -> Vec<String>; // :103
  pub fn to_win_ansi(text: &str) -> Vec<u8>;                    // :146
  pub(crate) fn fit(text: &str, font: Font, size: f32, max: f32) -> String; // :251
  pub(crate) type Rgb = (f32, f32, f32);
  pub(crate) const A4: (f32, f32) = (595.0, 842.0); pub(crate) const MARGIN: f32 = 56.0;
  pub(crate) enum Op { Text{..}, Rect{..}, Line{..}, Image { x: f32, y: f32, w: f32, h: f32, index: usize } }
  pub(crate) struct Page { pub ops: Vec<Op>, pub cover: bool, pub size: Option<(f32, f32)> } // None = A4
  pub(crate) struct Layout { .. }  // new, ops, new_page, remaining, ensure, text, rect, line,
                                   // paragraph, body, gap, bullets, subheading, heading, table (pdf.rs:269-482)
  pub(crate) struct PdfImage { pub width: u32, pub height: u32, pub rgb: Vec<u8> } // 8-bit DeviceRGB
  /// Header (kiri: `header`, kanan: `date`) dan footer ("Page n of N", kiri: `footer_left`) untuk halaman non-cover (pdf.rs:932-985).
  pub(crate) fn decorate(pages: &mut [Page], header: &str, date: &str, footer_left: &str);
  /// Tulis PDF: catalog, pages, 3 font, info (`title`), lalu (page, content) per halaman, gambar sebagai XObject `/Im{n}` (Flate, DeviceRGB).
  pub(crate) fn write_pdf(pages: &[Page], images: &[PdfImage], title: &str, compress: bool) -> Vec<u8>;
  ```
  `Layout::bullets` and `table` print the audit's `NONE` text for empty input today (pdf.rs:352-354, :407-409): give `Layout` a field `empty_text: &'static str` (audit passes `report::NONE`).
- `security_audit::pdf::render_with` (:1050) becomes `let mut pages = layout(doc); decorate(&mut pages, &header, &doc.date, "Confidential"); write_pdf(&pages, &[], &format!("{}: {}", doc.title, doc.project), compress)`; header text built exactly as :934-936.
- Object numbering with images: keep 1 Catalog, 2 Pages, 3-5 fonts, 6 Info; images get the next ids, then (Page, Content) pairs; each page's `/Resources` lists `/XObject << /Im0 n 0 R … >>` only when it uses images. Image op content: `q {w} 0 0 {h} {x} {y} cm /Im{index} Do Q`.
- [ ] **Step 1: Write failing tests:**
  - Before moving anything, add `audit_pdf_unchanged_after_extraction` to `security_audit/pdf.rs` tests: render `render_with(&sample_doc(3), false)`, replace the `/CreationDate (D:…Z)` value (written at pdf.rs:1093) with a fixed string, hash with `sha2::Sha256` (`sha2 0.11`, `Cargo.toml:172`) and compare to a constant. Get the constant by running the test once on the unchanged code and pasting the printed hex digest. (`sample_doc` must be deterministic; if it embeds the current time, fix its timestamps in the test first.)
  - `pdf_doc` tests: `image_page_has_xobject_and_draw_op` (one 2×1 image → bytes contain `/Subtype /Image`, `/Width 2`, `/Im0 Do`), `custom_page_size_in_mediabox`, `page_without_images_has_no_xobject_resources`.
- [ ] **Step 2:** `cargo test --lib -- pdf_doc audit_pdf_unchanged` → the new `pdf_doc` tests FAIL; the golden test PASSES on the old code (it is the guard).
- [ ] **Step 3:** Move the code, add images and page sizes.
- [ ] **Step 4:** `cargo test --lib -- pdf_doc security_audit::` → PASS (golden test still passes).
- [ ] **Step 5:** Commit `refactor(pdf): generic PDF writer shared by audit and diagram`.

### Task 2: PNG and PDF rendering (headless)

**Files:**
- Create: `src/diagram_export.rs` (`pub mod diagram_export;`)
- Test: same file

**Interfaces:**
- Consumes: `diagram_svg::{diagram_to_svg, SvgOptions, SvgTheme}`, `file_viewer::decode::{parse_svg, rasterize_svg, RgbaImage}`, `pdf_doc::{write_pdf, Page, Op, PdfImage}`.
- Produces:
  ```rust
  #[derive(Debug, thiserror::Error)]
  pub enum ExportError {
      #[error("The diagram is empty")] Empty,
      #[error("Could not render the diagram: {0}")] Render(String),
      #[error("Could not encode the image: {0}")] Encode(String),
  }
  pub struct Rendered { pub bytes: Vec<u8>, pub scaled_down: bool, pub width: u32, pub height: u32 }
  /// `scale` 2.0 = dua piksel per unit diagram (tajam di layar retina).
  pub fn diagram_png(state: &DiagramState, opts: &SvgOptions, scale: f32) -> Result<Rendered, ExportError>;
  /// Satu halaman seukuran diagram (1 pt per unit diagram), raster `scale` di atas putih.
  pub fn diagram_pdf(state: &DiagramState, opts: &SvgOptions, scale: f32) -> Result<Rendered, ExportError>;
  ```
  `scaled_down` = the effective scale (`rasterize_svg` clamps it, decode.rs:140-146) is below the requested one. PDF composites RGBA over white before building `PdfImage` (PDF image without SMask).
- [ ] **Step 1: Write failing tests:** `png_has_signature_and_size` (two tables, `scale 1.0` → bytes start with `\x89PNG`, width ≈ SVG width), `pdf_has_one_page_with_image`, `empty_diagram_is_error`, `png_of_huge_diagram_is_clamped` (2,000 generated nodes laid out in a 40×50 grid of 300×200 → `scaled_down` and max side ≤ 8192; mark `#[ignore]` if it takes > 5 s in debug and run it with `--release` in Step 4).
- [ ] **Step 2:** `cargo test --lib diagram_export` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --release --lib png_of_huge_diagram_is_clamped -- --include-ignored` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): render diagram to PNG and PDF`.

### Task 3: PNG/PDF export in the UI (background job)

**Files:**
- Modify: `src/diagram_view.rs`: `DiagramAction::ExportImage(DiagramImageFormat)` with `pub enum DiagramImageFormat { Png, Pdf }` (not `ImageFormat`, which would clash with `image::ImageFormat`) (next to `DiagramAction` :67); Export menu (:3979-4021) items "PNG image (.png)…" (`ICON_IMAGE`) and "PDF document (.pdf)…" (`ICON_PICTURE_AS_PDF`).
- Modify: `src/diagram_commands.rs`: `ExportImage(DiagramImageFormat)` → `Applied::App(DiagramAction::ExportImage(..))`.
- Modify: `src/window_egui/diagram.rs` `handle_diagram_action` (:235): pick the path on the UI thread with `rfd::FileDialog` (default name like `export_svg`, diagram_view.rs:180-189, extension by format); then `spawn_then_once(format!("diagram-export:{}", path.display()), async { spawn_blocking(move || render + write_atomic) }, |t, res| toast)`; state passed as `crate::diagram_links::persistable(state)` (owned clone). PNG uses `SvgOptions::from_state` (canvas look); PDF uses the same with `theme: SvgTheme::Light` (print). Success toast "PNG exported to {path}" plus " (scaled down to fit 8192 px)" when `scaled_down`.
- Modify: `src/window_egui/app_menu.rs`: Diagram menu "Export as PNG…", "Export as PDF…".
- Test: `src/window_egui/diagram.rs` tests, `src/window_egui/app_menu.rs`

- [ ] **Step 1: Write failing tests:** headless part is covered by Task 2; here: `export_image_command_returns_app_action`, keys in `NEW_COMMANDS`, and `export_job_writes_file` (call the job body function `fn export_image_job(state, format, path) -> Result<Rendered, String>` directly with a temp dir path, assert the file exists and starts with the PNG signature).
- [ ] **Step 2:** `cargo test --lib -- export_image app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --test no_block_on_in_ui` and glyph test PASS.
- [ ] **Step 5:** Commit `feat(diagram): export PNG and PDF`.

### Task 4: DBML export

**Files:**
- Create: `src/diagram_dbml.rs` (`pub mod diagram_dbml;`)
- Modify: `src/diagram_view.rs` Export menu: "DBML (.dbml)…" and "Copy DBML to clipboard" (inline, like `export_mermaid` :137 and the Mermaid clipboard item :4005)
- Modify: `src/window_egui/app_menu.rs`: Diagram menu "Export as DBML…"; `src/diagram_commands.rs` `ExportDbml`
- Test: `src/diagram_dbml.rs`

**Interfaces:**
- Produces:
  ```rust
  /// DBML dari model; `table_notes` = komentar tabel (DiagramState::table_comments).
  pub fn to_dbml(model: &ErModel, table_notes: &HashMap<String, String>) -> String;
  ```
- Output rules: `Table name {` with name quoted `"…"` unless `[A-Za-z_][A-Za-z0-9_]*`; column line `name type [pk, not null]` (type `unknown` when empty; quote types containing spaces/parentheses with `"…"`); `Note: '…'` with `'` escaped as `\'`; relations `Ref: child.col > parent.col` (inferred ones get a trailing `// inferred`); one `TableGroup "title" { t1 t2 }` per group; output sorted (entities are already sorted by `from_diagram`).
- [ ] **Step 1: Write failing tests:** `table_with_pk_and_not_null`, `odd_names_are_quoted`, `relations_and_groups`, `notes_are_escaped`.
- [ ] **Step 2:** `cargo test --lib diagram_dbml` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): export DBML`.

### Task 5: DBML import

**Files:**
- Modify: `src/diagram_dbml.rs`: `pub fn parse_dbml(text: &str) -> Result<ParsedEr, String>`
- Modify: `src/diagram_view.rs` Import menu (:3959-3969): "DBML (.dbml)…" → `import_dbml(state)` modelled on `import_mermaid` (:224-255): size guard, `parse_dbml`, warnings logged with `log::warn!("[DIAGRAM] DBML import …")`, `merge_into_state`, toast text with counts
- Modify: `src/window_egui/app_menu.rs` / `src/diagram_commands.rs`: "Import DBML…" (`ImportDbml`)
- Test: `src/diagram_dbml.rs`

**Interfaces:**
- Parser scope (a hand-written tokenizer: identifiers, `"quoted"`, `'string'`, `'''multi-line'''`, `` `expr` ``, `{ } [ ] ( ) : , . < > -`, `//` and `/* */` comments):
  - `Table [schema.]name [as alias] [settings] { columns; indexes { … } (skipped); Note: … (kept as nothing) }` → entity (`name` without schema; alias resolves in refs).
  - column settings: `pk` / `primary key`, `not null`, `null`, `unique`, `increment`, `default: …`, `note: …`, `ref: > t.c` / `< t.c` / `- t.c`.
  - `Ref [name]: a.b > c.d`, long form `Ref [name] { a.b > c.d }`: `>` = left is child, `<` = right is child, `-` = one-to-one (left is child); `<>` → warning "many-to-many ref skipped"; composite `(a, b)` → warning.
  - `TableGroup name { t1 t2 }` → `entity.groups` for each member.
  - `Enum`, `Project`, `Note`, `TablePartial`, unknown top-level blocks → skipped with a warning (brace-balanced skip).
  - `Err` only for an unterminated block or string (message with line number); everything else is a warning.
- [ ] **Step 1: Write failing tests:** `simple_table_and_ref`, `inline_ref_settings`, `alias_and_schema_qualified_names`, `long_form_ref_block`, `many_to_many_is_warning`, `table_group_sets_groups`, `enum_project_note_skipped_with_warnings`, `unterminated_block_is_error_with_line`, `dbdiagram_io_sample_imports` (fixture: a 30-line sample covering all of the above), `dbml_round_trip`.
- [ ] **Step 2:** `cargo test --lib diagram_dbml` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): import DBML`.

### Task 6: SQL DDL import

**Files:**
- Create: `src/diagram_ddl_import.rs` (`pub mod diagram_ddl_import;`)
- Modify: `src/diagram_view.rs` Import menu: "SQL DDL (.sql)…" → `import_ddl(state)` (same shape as Task 5; dialect from `state.engine` when Wave 5D is merged, else `None`)
- Modify: `src/window_egui/app_menu.rs` / `src/diagram_commands.rs`: "Import SQL DDL…" (`ImportDdl`)
- Test: `src/diagram_ddl_import.rs`

**Interfaces:**
- Produces:
  ```rust
  /// Parse DDL per statement (`connection::sql::split_sql_segments`, `#`-comment hanya untuk MySQL).
  /// Statement yang gagal di-parse atau bukan CREATE TABLE / ALTER TABLE ADD FK menjadi warning.
  pub fn parse_ddl(sql: &str, db: Option<&DatabaseType>) -> ParsedEr;
  ```
- Dialect: same mapping as `src/query_diagram/parse.rs:128-133`; on parse error retry with `GenericDialect` (as :134-139), then warn "Statement {n} skipped: {first 60 chars}".
- AST (sqlparser 0.62, verified in `~/.cargo/registry/src/*/sqlparser-0.62.0`): `Statement::CreateTable(CreateTable { name, columns, constraints, .. })` (ast/ddl.rs:2897); `ColumnDef { name, data_type, options }` (:1533) with `ColumnOptionDef { option }` (:1644) and `ColumnOption::{NotNull, Null, PrimaryKey(_), Unique(_), ForeignKey(ForeignKeyConstraint { foreign_table, referred_columns, .. })}` (:1896-1927); `TableConstraint::{PrimaryKey(PrimaryKeyConstraint { columns, .. }), ForeignKey(ForeignKeyConstraint { columns, foreign_table, referred_columns, .. })}` (ast/table_constraints.rs:55-82); `Statement::AlterTable(AlterTable { .. })` with `AlterTableOperation::AddConstraint { constraint, .. }` (ast/ddl.rs:129). Use `Ident::value` for names (no quotes) and the last part of `ObjectName` as the table id — the same reason as `connection::sql::object_name_plain` (connection/sql.rs:4-12).
- Column type = `data_type.to_string()`; `is_pk` from the column option or the table PK constraint; `nullable = Some(!not_null && !is_pk)`; FK `is_fk = true` on the child column. Composite FKs → warning.
- [ ] **Step 1: Write failing tests:** `create_table_with_inline_pk_and_fk`, `table_level_constraints`, `alter_table_add_foreign_key`, `quoted_identifiers_have_no_quotes`, `bad_statement_is_warning_not_error`, `mysql_hash_comments`, `pg_dump_style_schema_imports` (fixture with `SET`, `CREATE SEQUENCE`, `CREATE INDEX`, `ALTER TABLE ONLY public.orders ADD CONSTRAINT orders_user_fk FOREIGN KEY (user_id) REFERENCES public.users(id);`), `mssql_brackets`.
- [ ] **Step 2:** `cargo test --lib diagram_ddl_import` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; glyph test PASS for the new menu items.
- [ ] **Step 5:** Commit `feat(diagram): import SQL DDL`.

### Task 7: Docs

**Files:** `docs/USER_GUIDE.md` (export/import formats and limits: PNG max 8192 px, PDF raster, DBML subset, DDL subset), `docs/WHATS_NEW.md`, `AGENTS.md` layout table row for `src/pdf_doc.rs` ("Generic PDF writer: standard fonts, tables, images; used by Security Audit and diagram/data dictionary exports"), `docs/SECURITY_AUDIT.md` (one line: PDF writer now in `src/pdf_doc.rs`), roadmap §3.5 item 5 note.

- [ ] **Step 1:** Write.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(diagram): export and import formats`.
