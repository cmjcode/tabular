# Wave 4d: Word-Level Diff, Syntax Highlighting and Image Diff

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Diffs in the Git tab, Git Graph and Merge Review show syntax colours and mark the changed words inside a changed line. Changed images show old and new side by side instead of "Binary file".

**Architecture:**
- Headless `src/git/word_diff.rs` tokenizes a removed/added line pair and returns the changed byte ranges of each side (token LCS with a size cap).
- `git_diff_view` paints the text of each visible row from a `LayoutJob` built by the existing highlighter `syntax_ts::highlight_line(line, LanguageKind::Code(lang), dark)` (`src/syntax_ts.rs:1733`), with word-change rectangles under it. Both are computed only for visible rows and cached per tab in a `DiffDecor`.
- Image diff loads the old and new blob bytes in a job (`git show <rev>:<path>` / `:<path>` / the working file) and decodes them with `file_viewer::decode::decode_image` (`src/file_viewer/decode.rs:46`).

**Tech Stack:** Rust 2024, eframe/egui 0.36 (`LayoutJob`, `Painter::galley`), `image` 0.25 through `file_viewer::decode`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 5 ("Diff word-level dengan syntax highlight (`syntax_code.rs` sudah ada); diff gambar"). Gap: §2.3 row 5 (`src/window_egui/git_diff_view.rs`, plain monospace, binary = text "Binary file").

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English. Icons: `egui_icons::icons::ICON_*`.
- Headless code in `src/git/`. No git call or file read in a render path: image bytes load in a job (`GitUiState::spawn`, `git_jobs.rs:549`). Textures are uploaded in render from decoded pixels (allowed: no I/O).
- The render must stay light for 20,000-row diffs (`MAX_DIFF_ROWS`, `git_jobs.rs:43`): highlight and word diff only rows that `show_rows` gives, and cache by row index.
- Painter text keeps `FontId::monospace(FONT_SIZE)` (`git_diff_view.rs:12`). `override_font_id` does not reach the painter (see the module doc :5-6). Every `LayoutJob` section's `font_id` is set explicitly.
- Settings go in `GitSettings` (`src/git/repos.rs:102`) with `#[serde(default = ...)]`, edited in Preferences > Git (`src/window_egui/git_prefs.rs:87`).
- Builds on Wave 4a Task 5 (`DiffViewOpts`, `render_diff_with`). If 4a has not landed, add the new fields to `render_diff`'s parameters instead, with the same names.
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` stay green.

## Review Focus

1. **Tabs inside a line.** `expand_tabs` (`git_diff_view.rs:59`) turns `\t` into four spaces before painting. Word ranges are byte ranges of the raw text, so they must be mapped through the same expansion, or the highlight lands on the wrong characters. Test: `ranges_follow_tab_expansion` (Task 2).
2. **Multi-byte UTF-8 (Indonesian/Chinese text, emoji in strings).** Ranges must sit on char boundaries, and the x position uses char count, not bytes. Test: `utf8_ranges_on_char_boundaries` (Task 1).
3. **A very long minified line (100 KB of JS).** Word diff and highlight are skipped above `MAX_DECOR_LINE_BYTES` (2,000). The row still paints plain text, so there is no frame stall. Test: `long_lines_skip_decor` (Task 2).
4. **Light and dark theme.** The syntax colours must stay readable over the add/delete backgrounds in both themes. `highlight_line` already takes `dark`. The word-change background is a stronger alpha of the same add/del colour, not a new hue. Manual check in Task 3.
5. **Image deleted or added** (old or new side missing) and **an image over 20 MB** show a clear placeholder ("Added", "Deleted", "Image too large to preview (n MB)"), never a decode error. Test: `image_pair_sides` (Task 4).

---

### Task 1: Word diff (headless)

**Files:**
- Create: `src/git/word_diff.rs` (`pub mod word_diff;` in `src/git/mod.rs`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  pub const MAX_TOKEN_CELLS: usize = 40_000;
  /// Token: deret huruf/angka/_ , deret spasi, atau satu karakter lain.
  pub fn tokenize(s: &str) -> Vec<std::ops::Range<usize>>;
  #[derive(Debug, Clone, Default, PartialEq, Eq)]
  pub struct WordSpans { pub old: Vec<std::ops::Range<usize>>, pub new: Vec<std::ops::Range<usize>> }
  /// None bila terlalu besar (n*m > MAX_TOKEN_CELLS) atau kedua baris hampir tak sama (token sama < 30%).
  pub fn word_spans(old: &str, new: &str) -> Option<WordSpans>;
  ```
  - The algorithm is an LCS over tokens. The common prefix and suffix are trimmed first, the same way as `ai_query_fix::line_diff` (`src/ai_query_fix.rs:145`).
  - Adjacent changed tokens merge into one range, and whitespace-only ranges between two changed ranges merge into them.
- [ ] **Step 1: Write failing tests:**
  - `marks_changed_word`: `("let total = a + b;", "let sum = a + b;")` → `old == [4..9]`, `new == [4..7]`.
  - `identical_lines_have_no_spans`: both `Some(WordSpans::default())`.
  - `unrelated_lines_none`: `("abc def", "xyz 123 ;;")` → `None`.
  - `utf8_ranges_on_char_boundaries`: `("nama = 'Budi Santoso'", "nama = 'Budi Sántoso'")` → every range satisfies `is_char_boundary` at both ends.
  - `huge_input_none`: 300 single-char tokens on each side with all of them different → `None`.
- [ ] **Step 2:** `cargo test --lib git::word_diff` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): word-level spans for changed line pairs`.

### Task 2: Decorated row painting

**Files:**
- Modify: `src/window_egui/git_diff_view.rs` (`paint_cell` :76-113, `paint_unified` :306-352, `DiffViewOpts` from 4a)
- Test: `src/window_egui/git_diff_view.rs` (`#[cfg(test)]`, pure helpers)

**Interfaces:**
- Consumes: `word_spans` (Task 1); `syntax_ts::{highlight_line, LanguageKind}`; `file_viewer::CodeLang::from_path` (`src/file_viewer/lang.rs:945`).
- Produces:
  ```rust
  pub const MAX_DECOR_LINE_BYTES: usize = 2_000;
  #[derive(Default)]
  pub struct DiffDecor { words: HashMap<usize, Option<WordSpans>>, jobs: HashMap<(usize, bool /*right side*/), Arc<egui::Galley>>, key: u64 /* hash of rows len + lang + dark + flags; cache cleared when it changes */ }
  // DiffViewOpts gains:
  pub lang: Option<CodeLang>, pub syntax: bool, pub words: bool, pub decor: Option<&'a mut DiffDecor>,
  /// Petakan rentang byte teks mentah ke rentang kolom karakter setelah tab jadi 4 spasi.
  pub fn display_columns(raw: &str, r: std::ops::Range<usize>) -> std::ops::Range<usize>;
  ```
  - Holding `&mut DiffDecor` inside `DiffViewOpts` makes it not `Copy`. Make `render_diff_with` take `opts: DiffViewOpts` by value if needed.
  - Painting order per text cell: background, then word-change rects (`x = text_x + col * char_w`, colour = `add_mark`/`del_mark` with alpha 70 dark / 60 light), then the galley.
  - The galley comes from `ctx.fonts_mut(|f| f.layout_job(job))` with the job's sections forced to `FontId::monospace(FONT_SIZE)`, and it is clipped to the cell (`with_clip_rect`).
  - Lines longer than `MAX_DECOR_LINE_BYTES`, or with `lang == None`, fall back to the current `painter.text`.
  - Word spans are computed only for `RowKind::Change` rows with both sides (side-by-side). In unified mode the pair is the removed/added rows at the same index within the block (`unified_lines` :124 already groups the block).
- [ ] **Step 1: Write failing tests:** `ranges_follow_tab_expansion` (`display_columns("\tab", 1..3) == 4..6`); `utf8_columns` (`display_columns("é x", 3..4) == 2..3`); `long_lines_skip_decor` (a pure `fn decor_allowed(line: &str) -> bool` is false at 2,001 bytes).
- [ ] **Step 2:** `cargo test --lib window_egui::git_diff_view` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-ui): syntax colours and changed-word marks in diffs`.

### Task 3: Turn it on in every diff, with settings

**Files:**
- Modify: `src/window_egui/git_jobs.rs` (`GitTabState` :101 gains `pub decor: DiffDecor`; `set_patch` :173 resets it), `src/window_egui/git_view.rs` (`diff_body` :102-135 passes `lang` from the view path, plus flags), `src/window_egui/git_graph_view.rs` (:1242 diff render; the graph diff state gets its own `DiffDecor`), `src/window_egui/git_review_view.rs` (MR file diff uses `diff_body`), `src/git/repos.rs` (`GitSettings` :102: `diff_syntax: bool`, `diff_words: bool`, both default true), `src/window_egui/git_prefs.rs` (two checkboxes "Syntax highlighting in diffs", "Highlight changed words")
- Test: `src/git/repos.rs` (`settings_default_on` round trip: an old JSON without the keys deserializes to `true`)

**Interfaces:**
- Consumes: Task 2.
- Produces: `pub(crate) fn diff_lang(path: &str) -> Option<CodeLang>` in `git_view.rs` (uses `CodeLang::from_path(Path::new(path))`).
- [ ] **Step 1: Write failing test** `settings_default_on`.
- [ ] **Step 2:** `cargo test --lib git::repos` → FAIL.
- [ ] **Step 3:** Implement and wire all three diff places.
- [ ] **Step 4:** → PASS. Manual check in dark and light theme: a Rust, a SQL, a JSON and a YAML diff show colours, and a one-word change is marked. Turning the settings off brings back the plain view.
- [ ] **Step 5:** Commit `feat(git-ui): syntax-highlighted word diffs in Git, Git Graph and Merge Review`.

### Task 4: Image blobs (headless)

**Files:**
- Modify: `src/git/diff.rs` (new functions after `untracked` :214)
- Test: `src/git/diff.rs` (real repo via `test_support`)

**Interfaces:**
- Produces:
  ```rust
  pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum BlobSide { Missing, TooLarge(u64), Bytes(Vec<u8>) }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum BlobRef { Rev(String) /* "HEAD", hash */, Index, WorkingTree }
  pub fn blob(repo: &Path, at: &BlobRef, path: &str) -> Result<BlobSide, GitError>;
  pub fn is_image_path(path: &str) -> bool; // file_viewer::classify(Path::new(path), &[]) == FileKind::Image
  ```
  - `Rev(r)`: `cat-file -s r:path` for the size, then `cli::run` with `show r:path` (bytes, not `run_text`).
  - `Index`: the same with `:path`.
  - A missing object (`does not exist`/`exists on disk, but not in`) → `Missing`.
  - `WorkingTree` uses `std::fs::metadata` and then reads the file.
- Pairs per view:
  - Worktree: `(Index, WorkingTree)`
  - Staged: `(Rev("HEAD"), Index)`
  - Untracked: `(Missing, WorkingTree)`
  - Commit `{hash, parent}`: `(Rev(parent) or Missing, Rev(hash))`
  - Between: `(Rev(from), Rev(to))`
  - WorkingTree range: `(Rev(from), WorkingTree)`
- [ ] **Step 1: Write failing test** `image_pair_sides`:
  - Commit a 2×2 PNG (write the bytes with `image::RgbaImage::new(2,2).save`), then overwrite it with a 3×3 PNG.
  - `blob(Index)` and `blob(WorkingTree)` → both `Bytes`, and they differ.
  - `blob(Rev("HEAD"), "nope.png")` → `Missing`.
  - `is_image_path("a/b.PNG")` → true, `"x.svg"` → false.
- [ ] **Step 2:** `cargo test --lib git::diff` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): read old and new image blobs for diffs`.

### Task 5: Image diff view

**Files:**
- Modify: `src/window_egui/git_jobs.rs` (`GitTabState` gains `pub image: Option<ImageDiff>`; `JobResult::ImageDiff { tab_id, res }`; `open_file_diff` :1410 and `open_range_diff` :1447 spawn the image job when `is_image_path`), `src/window_egui/git_view.rs` (`diff_body`: when `st.binary` and `st.image` is set, call `render_image_diff`), `src/window_egui/file_viewer_ui.rs` (make `checker_texture` :963 `pub(crate)`)
- Test: `src/window_egui/git_jobs.rs` (`image_job_only_for_images`: a pure `fn wants_image(path: &str, binary: bool) -> bool`)

**Interfaces:**
- Consumes: `diff::blob`, `BlobRef`, `BlobSide` (Task 4); `file_viewer::decode::{decode_image, fit_within}` (`decode.rs:46`, :86).
- Produces:
  ```rust
  pub struct ImageSide { pub state: ImageState, pub bytes: u64 }
  pub enum ImageState { Missing, TooLarge, Error(String), Ready { image: Arc<RgbaImage>, info: ImageInfo, tex: Option<egui::TextureHandle> } }
  pub struct ImageDiff { pub old: ImageSide, pub new: ImageSide, pub mode: ImageDiffMode, pub blend: f32 }
  pub enum ImageDiffMode { SideBySide, Onion }
  pub fn render_image_diff(ui: &mut egui::Ui, d: &mut ImageDiff);
  ```
- Decoding happens in the job (`fit_within(img, 2048)`); render only uploads textures once.
- UI:
  - A toggle "Side by side | Onion skin" and, for Onion, a slider "Old ↔ New".
  - Each side: label "Before"/"After", "W × H px · size" (`file_viewer::human_size`), checkerboard behind.
  - Missing side: "Added" or "Deleted" in muted text. TooLarge: "Image too large to preview (n MB)".
- The Merge Review image diff is deferred (see below), so MR tabs keep the current text.
- [ ] **Step 1: Write failing test** `image_job_only_for_images`.
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check: change a PNG in a scratch repo. The worktree diff shows both sides, Onion blends them, and the Git Graph commit diff shows them too.
- [ ] **Step 5:** Commit `feat(git-ui): image diff side by side and onion skin`.

### Task 6: Docs

**Files:**
- Modify: `docs/GIT_CLIENT.md` ("Changes", "Git Graph", "Not included yet" — remove "syntax highlighting in diffs"), `docs/WHATS_NEW.md`
- [ ] **Step 1:** Write the docs: the two settings, image diff modes, the size limit.
- [ ] **Step 2:** Full gate: clippy, fmt, `cargo test`, `cargo test --test ui_english_strings`.
- [ ] **Step 3:** Commit `docs(git): syntax and word diffs, image diff`.

## Deferred

- **Image diff in Merge Review.** It needs blob downloads through the provider API for both revisions (more calls and token scopes). The local clone path from ADR 0014 could serve it later.
- **SVG visual diff.** SVG is text, so it shows as a highlighted text diff.
- **Word diff across lines that moved** (no move detection).
