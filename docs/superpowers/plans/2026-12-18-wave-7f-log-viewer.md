# Wave 7F: Log Viewer (outline)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: outline.** Expand each task with `superpowers:writing-plans` before execution.

**Goal:** Tail log files and container logs in a tab, filter by level and text, follow or pause, and jump from a stack-trace line (`src/orders/service.rs:120`, `at com.shop.Order(Order.java:42)`, `File "app.py", line 7`) to the file in the File Viewer.

**Architecture:** Headless `src/log_view/`: `source.rs` (file tail by polling `metadata().len()` every 500 ms from a reader thread, handles truncation/rotation by inode or size shrink; container source fed by Wave 7E), `parse.rs` (level detection, timestamp, JSON log lines `{"level":..,"msg":..}`), `links.rs` (stack-trace location extraction and resolution against project repo roots), `buffer.rs` (ring buffer `MAX_LINES = 200_000`, filtered index). UI `src/window_egui/log_viewer_ui.rs`: special tab "Logs: <name>", virtualised rows (`ScrollArea::show_rows`).

**Tech Stack:** `regex` (in tree). No `notify` crate (polling is portable and enough at 2 Hz; avoids FSEvents/inotify differences).

**Spec:** roadmap §4 row 5: "**Log viewer** (tail file dan log container, filter level, lompat dari stack trace ke file) | Debugging harian | M".

## Decisions

- D1 Jump to line needs File Viewer support for a target line: add `file_viewer_ui::open_path_at(t, path, line)` (Project Home trail notes "lompat ke baris di File Viewer menyusul", `AGENTS.md` Project Home row). Built in Task 5, shared with the terminal's link follow-up.
- D2 Only files the user picks (dialog, drag and drop, File Viewer "Open as Log") or project repo files; no auto-discovery of system logs.
- D3 Encoding: UTF-8 lossy; ANSI colour codes are stripped for matching and rendered as colours via the Wave 7B `screen` palette when present (reuse `terminal::screen::color_of` only if 7B is merged; otherwise strip).

## Review Focus

1. A 2 GB log opened: only the last 10 MB is read initially ("Load earlier" pages backwards); memory stays bounded by `MAX_LINES`.
2. Log rotation (`app.log` renamed, new file created) and truncation (`> app.log`) continue tailing the new content without duplicates.
3. Multi-line entries (stack traces) stay grouped with their first line when filtering by level.
4. Stack-trace paths that are relative, absolute from another machine (`/home/ci/build/src/x.rs`) or inside `node_modules`/vendor are resolved by longest suffix match against the project repos; unresolvable ones are plain text, not broken links.
5. Filter typing on 200 000 lines stays interactive (filter runs on a background thread with a generation counter; stale results are dropped).

## Tasks (outline)

1. **Ring buffer + filtered index** (`buffer.rs`): `push_lines`, `filter(level_mask, text, regex) -> Vec<u32>`; tests `ring_drops_oldest`, `filter_by_level_keeps_continuations`.
2. **Line parsing** (`parse.rs`): `pub fn level_of(line) -> Option<Level>` for `ERROR/WARN/INFO/DEBUG/TRACE`, bracketed and JSON forms; tests with fixtures from Rust `env_logger`, Laravel, Spring Boot, Node pino, Python logging.
3. **File source** (`source.rs`): `pub fn tail_file(path, from_end_bytes, tx: Sender<Chunk>, stop: Arc<AtomicBool>)`; tests `follows_appends`, `handles_truncation`, `handles_rotation` (temp files).
4. **Stack-trace links** (`links.rs`): `pub fn locations(line) -> Vec<(Range<usize>, String path, u32 line)>`, `pub fn resolve(path, roots) -> Option<PathBuf>`; tests per language pattern and `suffix_match_prefers_longest`.
5. **File Viewer `open_path_at`**: scroll to and highlight a line in code view; test `open_path_at_sets_target_line`.
6. **Log tab UI**: toolbar (level toggles with `Tone` colours, search, regex toggle, Follow/Pause, Clear, Wrap), virtualised list, link hover/click. Tests: `opening_same_file_reuses_tab`; visual check.
7. **Entry points, menu, docs**: File > Open Log File…, File Viewer "Open as Log", Docker panel "Logs" (7E), palette, `AGENTS.md` row, user guide.

## Left for later

Saved filters per project, highlight rules, log-to-test ("create a data check from this error"), remote tail over SSH (Wave 7I).
