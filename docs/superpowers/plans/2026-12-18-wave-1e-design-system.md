# Wave 1E: Incremental Design System (Tokens, One Widget Kit, One Confirm Dialog, Icons Instead of Emoji)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give the UI one shared vocabulary without a big-bang rewrite. Concretely:
- shared tokens for spacing, text size, radius and status colours in `style.rs`;
- one widget kit: `pill`, `icon_toggle`, `empty_state` and `section_header` live in `style.rs`, not in `http_client_widgets.rs` or private copies;
- one confirm dialog: `style::confirm_dialog` covers both destructive and neutral confirmations, and the Git copy goes away;
- icons come from `egui_icons::icons::ICON_*`: toasts, the Monitor and Users tab titles, and the worst emoji-heavy files are migrated, and a ratchet stops new emoji from coming in.

**Architecture:** Everything lands in the existing `src/window_egui/style.rs`. Tokens go in an inline `pub mod tokens`, which keeps the file a single module, so no `style/` directory and no import churn. Each migration task touches a bounded set of call sites and lowers a baseline file, so later waves can keep migrating file by file. Two guards make regressions fail CI:
- `tests/ui_glyph_coverage.rs` gains an emoji ratchet (`tests/emoji_icon_baseline.txt`) and the `U+FE0F` rule;
- a new `tests/ui_design_system.rs` checks that kit widgets are defined once and that no new ad hoc "Are you sure" confirmations appear.

**Tech Stack:** Rust 2024, eframe/egui 0.36, `egui_icons` 0.0.1 (Material Symbols in BMP Private Use Area `U+E000–U+F8FF`, MDI in `U+F0000+`).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.1 item 11 ("Token warna dan spasi di `style.rs`; satu kit widget (lebur `http_client_widgets.rs`); semua konfirmasi lewat `style::confirm_dialog`; emoji tersisa diganti `ICON_*`. Dikerjakan bertahap per file"). Baseline from the roadmap's audit table: 1265 hard-coded colours (today: 1269 `Color32::from_rgb*` across `src/`, 259 of them inside `style.rs` itself), ad hoc windows, three widget kits, emoji.

## Findings this plan is based on (verified 2026-12-18 on `roadmap/wave-1b`)

- **Correction (Task 2, measured in egui 0.36.2): `U+FE0F` does NOT draw a box.** The default fonts map it to a glyph with zero size and zero advance (test `variation_selector_is_invisible`), so it is not banned and was not stripped. The original finding follows. **`U+FE0F` (emoji variation selector) draws a replacement box.** No loaded font maps it: fontTools check of `Ubuntu-Light`, `NotoEmoji-Regular`, `emoji-icon-font`, `Hack-Regular` (epaint_default_fonts 0.36.2) and the three `egui_icons` fonts. `epaint::text::font::invisible_char` does not list it either. As a result, `"✏️ Rename Folder"`, `"🛡️"` and `"🗑️ Drop User"` render the emoji followed by a box. There are about 128 occurrences in 38 files. The largest are `user_manager.rs` (21), `window_egui/sidebar_tree.rs` (17) and `window_egui/app_impl.rs` (11), followed by `dialog_backup_restore.rs`, `sidebar_database.rs`, `schema_menus.rs`, `render_dialogs.rs`, `connection_mgr.rs`, `query_profiler/graph.rs` and `editor.rs`.
- **Every other non-ASCII glyph in UI strings has a font today**, except `⌥` (only in `keymap.rs`, which is allowlisted as parser input). Arrows and box drawing (`→ ● ▼ └ ─ ↑ ↓ ↵ ⇧`) are missing from Ubuntu-Light, but `src/lib.rs::initialize_icon_fonts` registers Hack as the last Proportional fallback (`"tabular-symbol-fallback"`), so they render. They are therefore **not** added to `MISSING_GLYPHS`.
- **Emoji used as icons** (character ranges `U+2139`, `U+2300–U+23FF` except `⌘ U+2318`, `U+2460–U+27BF`, `U+2B00–U+2BFF` and `U+1F000–U+1FAFF`, inside string literals, outside log macros and test modules): about **588 in 49 files**. They render through NotoEmoji, but they clash with the Material icon set and cannot be tinted. Per file:

  | Count | File | Glyphs |
  |---|---|---|
  | 77 | `src/window_egui/sidebar_tree.rs` | ⏳❌📦💬⚡🔧👥📋🔄🔌🔗▶⏹➕📂📁✏📊🔀💾📥🗑📜🔍📝🔁🗄📑 |
  | 71 | `src/user_manager.rs` | 🔗👥➕🛡●📜⚠🔍✅✖🔄👑👤🗑🔑👈⚡📋👁🔒🚀↺📖✏❌💾🗄🌐 |
  | 50 | `src/data_table/render_data.rs` | 🔍✖⚠📌🔽🔼🔗🔄📋📄📝📊💾📥⏱❌⚡ |
  | 35 | `src/data_table/inspector.rs` | 🖼📄🔍📋⚠🌳📝📦✖▶📁▼📂📑📐 |
  | 32 | `src/window_egui/app_impl.rs` | 📁➕📂📄🌐⬇📌⬅➡📑📊📝⚡👥✅ |
  | 26 | `src/dialog_backup_restore.rs` | 💾📁⚙🛠📋⛔🔄🚀📥📂⚠⚡✅🎉❌ |
  | 26 | `src/sync/ui_teams.rs` | 👥🔒🔄🗑⚑🚫🔌📝🌐📁☁●👤✉📞 |
  | 25 | `src/query_profiler/graph.rs` | ⚡📝💡🌲📊⏱💰📦⚠➕➖🔄🔍✅📋 |
  | 24 | `src/dialog_export_import_all.rs` | 📦✅❌📁📋🔌📝🌐📜⏳📥🔍⚙ |
  | 17 | `src/window_egui/schema_menus.rs` | 📜💾✏📝🔧🗑➕👥📋🔄 |
  | 16 | `src/window_egui/render_dialogs.rs` | ❌👍📋💬●⏳▶⚠✏📁 |
  | 14 | `src/sync/ui_collab.rs` | ☁⚠🔑●🔄🗑 |
  | 13 | `src/dialog.rs` | 📊❤🔄⚠💾📁🔥○🗑➕ |
  | 12 each | `src/diagram_view.rs`, `src/sidebar_collection.rs`, `src/index_check.rs` | ⚙⚡➕🔍🔗🔎🏷✖ / 🌐➕📁✏📄📂 / ⚠ℹ✅ |
  | 10 | `src/dialog_copy_database.rs` | 📋🎯ℹ⚠⚙⛔✅🔄🚀 |
  | 9 each | `src/dba_monitor.rs`, `src/editor_autocomplete_new.rs`, `src/data_table/grid_ui.rs` | ⏳⚠✅⚡📋🔄⛔ / 📦🏷⚡📄🔧🔗🔖⚠ℹ / ⚠ |
  | 6 each | `src/models/enums.rs` (`DatabaseType::icon`), `src/data_table/pagination.rs` | 🐬🐘📄🔴🍃🌐 / 📡💾🔢⬇⬆❌ |
  | 5 each | `src/editor.rs`, `src/http_client.rs`, `src/window_egui/search.rs`, `src/sync/ui_vault_setup.rs` | ⚡👥🔍✨ / ● / 🔍📁📋🔧 / ⚠🔐📋🔓 |
  | 4 each | `src/window_egui/notifications.rs` (toast icons), `src/window_egui/update.rs` | ✅⛔⚠ℹ / 🚀➡✅ |
  | ≤3 | 26 more files, incl. `src/window_egui/style.rs:1351` (`⚡` in `render_execution_pill`) | |

  The scan rules are defined exactly in Task 1. The test's own numbers replace these.
- **Toast icons are emoji while the notification history uses icons.** `src/window_egui/notifications.rs:33` `ToastKind::icon` returns `"✅" "⛔" "⚠" "ℹ"`. `src/window_egui/notification_center.rs:11` `kind_icon` returns `ICON_CHECK_CIRCLE`, `ICON_ALERT_CIRCLE`, `ICON_ALERT`, `ICON_INFORMATION_OUTLINE`. The two files also duplicate the same four RGB accents.
- **Tab titles with emoji:**
  - `src/editor.rs:197` `format!("⚡ Monitor: {}", conn_name)` in `open_dba_monitor_tab`;
  - `src/editor.rs:238` `format!("👥 Users: {}", conn_name)` in `open_user_manager_tab`;
  - `src/window_egui/app_impl.rs:3106` uses the same `"👥 Users: {}"` for `UserManagerAction::OpenInSqlTab`;
  - `app_impl.rs:2082` builds the drag ghost title with `📌`/`📑`.

  Session restore reopens these tabs by kind (`SessionTabKind::DbaMonitor`/`UserManager`, `src/session_restore.rs:74-80`), not by title, so changing the title is safe. Precedent for an icon in a title: `src/diagram_view.rs:5305` (`ICON_STORAGE`) and `src/data_table/render_structure.rs:262` (`ICON_VIEW_COLUMN`).
- **Three widget kits:**
  - `src/window_egui/style.rs`: buttons `btn_primary_ctx`, `btn_secondary`, `btn_danger_ctx`, `btn_success_ctx`, `btn_field_action*`; colours `theme_danger`, `theme_success`, `theme_warning`, `theme_info`, `theme_muted_text`, `nav_*`; plus `render_badge`, `render_close_icon_button` (paints `"×"`), `render_modal_header`, `render_modal_card`, `confirm_dialog`, `type_to_confirm`, `clear_type_to_confirm`, `render_shortcut_badge`, `render_execution_pill`.
  - `src/http_client_widgets.rs`: `pill` (:151), `icon_toggle` (:176), `empty_state` (:196), plus HTTP-specific `render_tab_strip`, `CodeView`, `render_kv_table`, ….
  - Private copies: `security_audit_ui.rs:924 fn empty_state`, `integration_test_ui.rs:1196 fn section_header`, `integration_test_ui.rs:2858 fn empty_state`, `data_health_ui.rs:377 fn empty_state`.
- **Two confirm dialogs and several ad hoc ones:**
  - `style::confirm_dialog(ctx, id_salt, title, body, danger_label) -> ConfirmChoice` (`style.rs:1163`). It always shows a danger button and "This cannot be undone.", and its Cancel button is a plain `ui.button`.
  - `git_view::confirm_dialog(ctx, id, title, message, confirm_label, danger: bool) -> ConfirmOutcome` (`git_view.rs:430`), used by `git_sidebar.rs:1492` and `git_review_view.rs:630`. It has a primary or danger button, its Cancel is `btn_secondary`, and it has no irreversible note.
  - Ad hoc windows:
    - `integration_test_ui.rs:5389 confirm_delete_modal` ("Delete suite?")
    - `render_dialogs.rs:2218 render_clear_history_confirmation` ("Confirm Clear History")
    - `sync/ui_teams.rs:1399 render_delete_team_dialog`
    - `user_manager.rs:~3393` ("Confirm Drop User")
    - `dba_monitor.rs:1690 render_confirm_modal` (Kill/Cancel PID, shows process details)
    - `schema_actions.rs:~1524`
    - `git_graph_dialogs.rs:216, 341`
    - `app_impl.rs:~3435, ~3480`
- **Spacing and size literals cluster:**
  - `add_space`: 4.0 (319), 8.0 (242), 6.0 (236), 2.0 (102), 10.0 (75), 12.0 (71);
  - `.size`: 11.0 (165), 12.0 (158), 11.5 (106), 14.0 (65), 13.0 (56).

  The token scale below takes these values.

## Global Constraints

- Branch `roadmap/wave-1e` from `main`, in worktree `.worktrees/wave-0`. Other Wave 1 sub-plans may run in parallel and edit the same big files (`app_impl.rs`, `sidebar_tree.rs`). Keep each edit local to the lines a task names; never reformat whole files. Never use `git stash`.
- Comments and doc comments are in Bahasa Indonesia. UI strings are in English (`tests/ui_english_strings.rs`).
- Icons come from `egui_icons::icons::ICON_*` and are used as `.codepoint` inside `format!("{} Label", ICON_X.codepoint)`, the existing pattern (e.g. `dialog.rs:2072`). Check that a constant exists before using it: `grep -n "pub const ICON_NAME:" ~/.cargo/registry/src/*/egui_icons-0.0.1/src/icons.rs`. Every name in the mapping table below has been checked. `ICON_STAR` and `ICON_STAR_BORDER` share a codepoint; never use them to tell two states apart.
- Do not add a `.family(Monospace)` to labels that carry an icon codepoint. Icon fonts are in both families (`initialize_icon_fonts`), but Proportional is the primary one.
- Gates for every task: `cargo clippy --all-targets -- -D warnings` clean; `rustfmt --edition 2024 <each changed file>` (never `cargo fmt -- file`, which formats the whole crate); `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system` plus the task's unit tests. The full `cargo test` runs at the end of the wave. `perf_big_document` is load-sensitive in the full suite; rerun it alone before calling it a regression.
- Disk is nearly full: if `target/debug/incremental` is over ~10 GB and no cargo process is running, delete it before building.
- After any task that changes visible icons, do one visual check: take a screenshot with a temporary `examples/` binary and `ViewportCommand::Screenshot`, with `HOME` and `TABULAR_DATA_DIR` pointing at a scratch dir. Confirm the icons render and no box appears, then delete the example.
- No colour or size change beyond what a task names. Tokens are introduced, not mass-applied.

### Emoji → icon mapping (use consistently)

| Emoji | Icon | Emoji | Icon |
|---|---|---|---|
| ⚡ (run/execute/reconnect) | `ICON_BOLT` | ⚡ (monitor tab) | `ICON_MONITOR_HEART` |
| 👥 (users, roles, team) | `ICON_ACCOUNT_GROUP` | 👤 | `ICON_PERSON` |
| 👑 | `ICON_SHIELD_CROWN` | 🛡 | `ICON_SHIELD` |
| 🔍 🔎 | `ICON_SEARCH` | 📋 | `ICON_CONTENT_COPY` |
| 🔄 🔁 ↺ | `ICON_REFRESH` | 🔌 (disconnect) | `ICON_POWER_OFF` |
| 🔧 ✏ | `ICON_EDIT` | 📝 | `ICON_EDIT_NOTE` |
| 🔗 | `ICON_LINK` | ▶ | `ICON_PLAY_ARROW` |
| ⏹ | `ICON_STOP` | ➕ | `ICON_ADD` |
| 📁 | `ICON_FOLDER` | 📂 | `ICON_FOLDER_OPEN` |
| 📊 (diagram) | `ICON_SITEMAP` | 📊 (chart/stats) | `ICON_BAR_CHART` |
| 🔀 (diff) | `ICON_DIFFERENCE` | 💾 | `ICON_SAVE` |
| 📥 (restore/import) | `ICON_SETTINGS_BACKUP_RESTORE` / `ICON_DOWNLOAD` | 🗑 | `ICON_DELETE` |
| ⏳ | `ICON_HOURGLASS_EMPTY` | ❌ ⛔ (error) | `ICON_ERROR` |
| ✅ | `ICON_CHECK_CIRCLE` | ⚠ | `ICON_WARNING` |
| ℹ | `ICON_INFO` | 🔑 | `ICON_KEY` |
| 🔒 | `ICON_LOCK` | 👁 | `ICON_VISIBILITY` |
| 🚀 | `ICON_ROCKET_LAUNCH` | 🌐 | `ICON_PUBLIC` |
| 🗄 | `ICON_DATABASE` | 📜 📄 | `ICON_DESCRIPTION` |
| ✖ (clear/close) | `ICON_CLOSE` | 📦 | `ICON_INVENTORY_2` |
| 💬 | `ICON_CHAT_BUBBLE_OUTLINE` | 📌 | `ICON_PUSH_PIN` |
| 📑 | `ICON_TAB` | 📖 (read-only) | `ICON_MENU_BOOK` |
| 🐬 MySQL | `ICON_DOLPHIN` | 🐘 PostgreSQL | `ICON_ELEPHANT` |
| 📄 SQLite | `ICON_FILE_DOCUMENT_OUTLINE` | 🔴 Redis | `ICON_MEMORY` |
| 🍃 MongoDB | `ICON_LEAF` | ✨ (AI) | `ICON_AUTO_AWESOME` |
| ⬇ | `ICON_DOWNLOAD` | 👈 (hint) | drop the emoji, keep the text |

If no icon fits, drop the emoji and keep the text. Never replace an emoji with another emoji.

## Review Focus

1. **No box glyph anywhere after the wave.** `U+FE0F` is in `MISSING_GLYPHS` and the scan finds none. Test: `ui_strings_do_not_use_missing_glyphs` (Task 2).
2. **The emoji count only goes down.** A file over its baseline fails. A file under its baseline also fails until the baseline is lowered, so progress is recorded. Test: `emoji_icons_do_not_grow` (Task 1).
3. **Toasts and the notification history show the same icon and colour for a kind**, both from `ToastKind`. Test: `toast_icons_come_from_icon_font` (Task 4).
4. **A neutral confirmation (e.g. Git checkout) never shows "This cannot be undone." or a red button.** A destructive one always shows both. Esc cancels both. Test: `confirm_dialog_escape_cancels_and_tone_controls_note` (Task 6).
5. **Session restore still reopens Monitor and Users tabs after the title change.** Existing `session_restore` tests pass unchanged; the restore matches by kind, not by title (Task 7).

---

### Task 1: Emoji ratchet guard

**Files:**
- Modify: `tests/ui_glyph_coverage.rs`
- Create: `tests/emoji_icon_baseline.txt`

**Interfaces:**
- New test `emoji_icons_do_not_grow`, modelled on `tests/no_block_on_in_ui.rs` (same baseline file format: `# comment` lines, then `<path relative to repo> <count>`; same over/under messages).
- Scanner rules (also used by the existing `MISSING_GLYPHS` scan; port the `cfg(test)` rule from `no_block_on_in_ui.rs::count_text`):
  - Stop at `#[cfg(test)]` only when the next line starts a `mod `. A `cfg(test)` helper fn does not end production code.
  - Skip lines starting with `//`, `*`, `/*` and `#[`.
  - Skip the whole invocation of a log or print macro (`log::*!`, `debug!`, `info!`, `warn!`, `error!`, `trace!`, `println!`, `eprintln!`, `print!`, `eprint!`) across lines by tracking parenthesis depth outside string literals. Multi-line log arguments are common, e.g. `sidebar_tree.rs:180`.
  - Count only characters inside string literals: `U+2139`, `U+2300–U+23FF` except `U+2318 ⌘`, `U+2460–U+27BF`, `U+2B00–U+2BFF`, `U+1F000–U+1FAFF`.
  - Allowlist: `keymap.rs` (parser input) and `window_egui/git_graph_text.rs`. The second maps gitmoji shortcodes in commit messages to emoji on purpose; see its module doc.
- An `#[ignore]` helper test, `print_emoji_baseline`, prints the current counts in baseline format so the file can be regenerated: `cargo test --test ui_glyph_coverage -- --ignored --nocapture`.

- [ ] **Step 1:** Write `emoji_icons_do_not_grow` and the helper; extract the shared scanner fns (`production_lines(text) -> impl Iterator<Item=(usize,&str)>`, `string_literals(line)`).
- [ ] **Step 2:** `cargo test --test ui_glyph_coverage` → FAIL, because the baseline file is missing.
- [ ] **Step 3:** Generate `tests/emoji_icon_baseline.txt` with the helper. Its header comment (Bahasa Indonesia) says: the number may not go up; lower it when emoji are replaced; use `egui_icons::icons::ICON_*`. Expect about 588 in 49 files.
- [ ] **Step 4:** → PASS. Check that `ui_strings_do_not_use_missing_glyphs` still passes with the new `cfg(test)` rule. If it finds new hits that were hidden behind a single `cfg(test)` item, fix them in this task.
- [ ] **Step 5:** Commit `test(ui): ratchet emoji used as icons in UI strings`.

### Task 2: Remove the emoji variation selector (U+FE0F)

**Files:**
- Modify: the 38 files that contain `U+FE0F` (list with `grep -rl $'\uFE0F' src`)
- Modify: `tests/ui_glyph_coverage.rs` (`MISSING_GLYPHS` += `'\u{FE0F}'`, plus a font-level check)

**Interfaces:**
- New test `variation_selector_draws_a_box` in `tests/ui_glyph_coverage.rs`. With `egui::Context::default()` and default fonts, run one empty frame (`ctx.run(RawInput::default(), |_| {})`) so the fonts are loaded, then lay out `"✏"` and `"✏\u{FE0F}"` with `FontId::proportional(14.0)` and assert that the second is wider. This documents why the character is banned and fails if a future egui starts hiding it; in that case the ban can be lifted.

- [ ] **Step 1:** Write `variation_selector_draws_a_box` and add `'\u{FE0F}'` to `MISSING_GLYPHS` with the comment `// variation selector emoji; tidak ada di font mana pun, tampil kotak setelah emoji`.
- [ ] **Step 2:** `cargo test --test ui_glyph_coverage` → `ui_strings_do_not_use_missing_glyphs` FAILS, listing about 128 lines.
- [ ] **Step 3:** Delete every `U+FE0F` outside test modules. This is a mechanical strip with no other change; the base emoji stays and Tasks 7-10 replace it later. Check `git diff --stat` touches only those files and `git diff` shows only removed `U+FE0F` bytes (`git diff --word-diff-regex=.`).
- [ ] **Step 4:** → PASS. The emoji baseline is unchanged, because `U+FE0F` is outside the counted ranges.
- [ ] **Step 5:** Commit `fix(ui): drop emoji variation selectors that rendered as a box`.

### Task 3: Design tokens and status tones in `style.rs`

**Files:**
- Modify: `src/window_egui/style.rs` (new inline `pub mod tokens`, `Tone`, `tone_color`, and a `#[cfg(test)] mod tests` at the end of the file)

**Interfaces:**
- Produces:
  ```rust
  /// Token desain bersama. Nilai diambil dari literal yang paling sering dipakai.
  pub mod tokens {
      pub const SPACE_2XS: f32 = 2.0;
      pub const SPACE_XS: f32 = 4.0;
      pub const SPACE_SM: f32 = 6.0;
      pub const SPACE_MD: f32 = 8.0;
      pub const SPACE_LG: f32 = 12.0;
      pub const SPACE_XL: f32 = 16.0;
      pub const SPACE_2XL: f32 = 24.0;
      pub const TEXT_CAPTION: f32 = 11.0;
      pub const TEXT_SMALL: f32 = 12.0;
      pub const TEXT_BODY: f32 = 13.0;
      pub const TEXT_TITLE: f32 = 14.0;
      pub const TEXT_HEADING: f32 = 16.0;
      pub const ICON_INLINE: f32 = 15.0;   // = ukuran ikon ai_icon_button / icon_toggle
      pub const ICON_EMPTY_STATE: f32 = 36.0;
      pub const RADIUS_SM: u8 = 4;          // badge, shortcut badge
      pub const RADIUS_MD: u8 = 6;
      pub const RADIUS_LG: u8 = 8;          // kartu, toast
      pub const RADIUS_PILL: u8 = 10;
  }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum Tone { Success, Danger, Warning, Info, Muted }
  pub fn tone_color(ctx: &egui::Context, tone: Tone) -> egui::Color32; // theme_success / theme_danger / theme_warning / theme_info / theme_muted_text
  ```
- Existing helpers in `style.rs` that already use these literals switch to the constants where the value is identical, for example `render_badge`'s `corner_radius(4.0)` → `RADIUS_SM`. No visual change. Callers outside `style.rs` are not touched in this task.
- The token list and the rule "new UI code uses `style::tokens` and `Tone`" go into `AGENTS.md` → Conventions, as one line.

- [ ] **Step 1: Write failing tests** in `style.rs`:
  - `token_scales_increase`: the `SPACE_*`, `TEXT_*` and `RADIUS_*` sequences are each strictly increasing.
  - `tone_color_matches_theme_helpers`: on `egui::Context::default()`, for each `Tone`, `tone_color` equals the matching `theme_*` helper. Run it in dark and light, switching with `ctx.set_visuals(egui::Visuals::light())`.
- [ ] **Step 2:** `cargo test --lib style::tests` → FAIL.
- [ ] **Step 3:** Implement, and add the AGENTS.md line.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(style): shared spacing, text, radius tokens and status tones`.

### Task 4: Toasts use icons and theme tones

**Files:**
- Modify: `src/window_egui/notifications.rs` (`ToastKind::icon`, `ToastKind::accent`, `show`)
- Modify: `src/window_egui/notification_center.rs` (delete `kind_icon`, use `ToastKind`)
- Modify: `src/window_egui/style.rs` (`render_close_icon_button`: paint `ICON_CLOSE.codepoint` instead of `"×"`)

**Interfaces:**
- `pub(crate) fn icon(self) -> &'static str` returns `ICON_CHECK_CIRCLE` / `ICON_ALERT_CIRCLE` / `ICON_ALERT` / `ICON_INFORMATION_OUTLINE` `.codepoint`, the set the notification center already uses.
- `pub(crate) fn tone(self) -> style::Tone`. `pub(crate) fn accent(self, ctx: &egui::Context) -> egui::Color32` is `style::tone_color(ctx, self.tone())`.
- `render_notification_center` uses `record.kind.icon()` and `record.kind.accent(ui.ctx())`.
- The toast frame uses `tokens::RADIUS_LG` and `tokens::TEXT_BODY` (the same values as today).

- [ ] **Step 1: Write failing test** (in the existing `history_tests` module, or a new `#[cfg(test)] mod kind_tests`):
  - `toast_icons_come_from_icon_font`: for each kind, every char of `icon()` is in `U+E000..=U+F8FF` or `U+F0000..=U+FFFFD`, and the four icons are distinct.
- [ ] **Step 2:** `cargo test --lib notifications` → FAIL.
- [ ] **Step 3:** Implement, and remove the duplicated RGB table from `notification_center.rs`.
- [ ] **Step 4:** → PASS. Lower the `notifications.rs` baseline by 4 (the line goes away). Visual check: show one toast of each kind and the close button.
- [ ] **Step 5:** Commit `feat(ui): toasts use the icon set and theme colours shared with notification history`.

### Task 5: One widget kit: move `pill`, `icon_toggle`, `empty_state`; add `section_header`

**Files:**
- Modify: `src/window_egui/style.rs` (receives the four fns)
- Modify: `src/http_client_widgets.rs` (delete `pill`, `icon_toggle`, `empty_state`; its own call at :600 uses `style::icon_toggle`)
- Modify: `src/http_client.rs` (call sites at ~2153, 2363, 3046, 3048, 3057, 3151, 3187, 3239, 3316, 3354, 3500)
- Modify: `src/window_egui/file_viewer_ui.rs` (~685, 763, 887, 892, 944)
- Modify: `src/window_egui/integration_test_ui.rs` (delete `fn section_header` at :1196; 15 calls → `style::section_header`)
- Modify: `src/window_egui/security_audit_ui.rs` (delete `fn empty_state` at :924; the caller at :672 does `ui.add_space(60.0)` then `style::empty_state(ui, ICON_SHIELD.codepoint, "No audit yet", "Choose what to check on the left, then press Run audit.")`)
- Create: `tests/ui_design_system.rs`

**Interfaces:**
- `style::pill`, `style::icon_toggle` and `style::empty_state` keep the exact signatures they had in `http_client_widgets.rs`, and their bodies use tokens (`ICON_EMPTY_STATE`, `RADIUS_PILL`, …) with identical values.
- `pub fn section_header(ui: &mut egui::Ui, icon: &str, title: &str, hint: Option<&str>)` keeps the body of `integration_test_ui.rs:1196`. The hint is drawn as `.small()` + `weak_text_color()`, as `integration_test_ui::weak` does.
- `tests/ui_design_system.rs` → `kit_widgets_are_defined_once`: across `src/`, `fn pill(`, `fn icon_toggle(`, `fn section_header(` and `fn empty_state(` are defined only in `src/window_egui/style.rs`. Two definitions are allowlisted with a reason comment: `window_egui/data_health_ui.rs` and `window_egui/integration_test_ui.rs` `empty_state`, which are onboarding cards with action buttons, not the generic empty state.

- [ ] **Step 1:** Write `kit_widgets_are_defined_once` → FAIL (definitions are still in `http_client_widgets.rs`, `security_audit_ui.rs` and `integration_test_ui.rs`).
- [ ] **Step 2:** Move the fns and update all callers. `use crate::window_egui::style;` where missing.
- [ ] **Step 3:** `cargo check`, then the test → PASS.
- [ ] **Step 4:** Visual check: an HTTP tab with no response (empty state, pills), Security Audit with no run, an integration-test suite (section headers).
- [ ] **Step 5:** Commit `refactor(ui): one widget kit in style for pills, icon toggles, empty states and section headers`.

### Task 6: One confirm dialog

**Files:**
- Modify: `src/window_egui/style.rs` (`confirm_dialog` gains a sibling `confirm_dialog_with`)
- Modify: `src/window_egui/git_view.rs` (delete `confirm_dialog` and `ConfirmOutcome`), `src/window_egui/git_sidebar.rs:1492`, `src/window_egui/git_review_view.rs:630`
- Modify: `src/window_egui/integration_test_ui.rs:5389` (`confirm_delete_modal`), `src/window_egui/render_dialogs.rs:2218` (`render_clear_history_confirmation`), `src/sync/ui_teams.rs:1399` (`render_delete_team_dialog`), `src/user_manager.rs:~3385` (drop user)
- Modify: `tests/ui_design_system.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum ConfirmTone { Destructive, Neutral }
  pub struct ConfirmSpec<'a> {
      pub title: &'a str,        // pertanyaan, mis. "Delete suite?"
      pub body: &'a str,
      pub action_label: &'a str,
      pub tone: ConfirmTone,
      pub irreversible: bool,    // tampilkan "This cannot be undone."
  }
  pub fn confirm_dialog_with(ctx: &egui::Context, id_salt: &str, spec: &ConfirmSpec) -> ConfirmChoice;
  ```
  `confirm_dialog(ctx, id_salt, title, body, danger_label)` stays as a thin wrapper (`Destructive`, `irreversible: true`), so its existing callers in `http_client.rs:1478`, `security_audit_ui.rs:560` and `render_dialogs.rs:1944/2292/2324/2356` do not change.
- Button rules for both tones: Cancel is always `btn_secondary` on the left of the action button. `Destructive` → `btn_danger_ctx`; `Neutral` → `btn_primary_ctx`. Esc and the header close button mean Cancelled.
- Git: `danger` maps to `Destructive` with `irreversible: false` (the Git bodies already say when something cannot be undone), and non-danger maps to `Neutral`. `ConfirmOutcome` becomes `style::ConfirmChoice`.
- The ad hoc dialogs keep their state flags (`st.confirm_delete_suite`, `show_clear_history_confirm`, `team_to_delete`, `drop_confirm_user`) and only swap the window code for `confirm_dialog_with`. Drop user puts its DDL preview in the body after a blank line. Titles become questions: "Delete suite?", "Clear query history?", "Delete team?", "Drop user?".
- `tests/ui_design_system.rs` → `no_new_are_you_sure_dialogs`: string literals containing `"Are you sure"` may appear only in files listed in `ARE_YOU_SURE_ALLOWED`. After this task that list is `dba_monitor.rs` and `window_egui/render_dialogs.rs` (drop database, which needs `type_to_confirm` and stays as is). The test also fails when an allowlisted file no longer has a hit, so the list shrinks.

- [ ] **Step 1: Write failing tests:**
  - `confirm_dialog_escape_cancels_and_tone_controls_note` (in `style::tests`): run `ctx.run(RawInput::default(), …)` once → `Pending`. Run with an `Event::Key { key: Escape, pressed: true, .. }` → `Cancelled`. A pure helper `fn confirm_note(spec: &ConfirmSpec) -> Option<&'static str>` returns `Some("This cannot be undone.")` only for `irreversible`, and `fn confirm_is_danger(tone)` is true only for `Destructive`.
  - `no_new_are_you_sure_dialogs`.
- [ ] **Step 2:** `cargo test --lib style::tests` and `cargo test --test ui_design_system` → FAIL.
- [ ] **Step 3:** Implement `confirm_dialog_with`, rewrite `confirm_dialog` on top of it, then migrate Git and the four ad hoc dialogs.
- [ ] **Step 4:** → PASS. Visual check: Git checkout (neutral), Git discard (destructive), delete suite, clear history.
- [ ] **Step 5:** Commit `refactor(ui): one confirm dialog for destructive and neutral confirmations`.

### Task 7: Tab titles, DB type icons, editor menu: emoji → icons

**Files:**
- Modify: `src/editor.rs` (:197, :238, context menu :3768 `🔍 Go to DDL / Structure`, :3775 `⚡ Execute Statement`, AI placeholder :4997 `"-- ✨ AI: Thinking...\n"`)
- Modify: `src/window_egui/app_impl.rs` (:3106 users title, :2082 drag ghost `📌`/`📑`)
- Modify: `src/models/enums.rs:259` (`DatabaseType::icon`)
- Modify: `src/window_egui/style.rs:1351` (`render_execution_pill` `⚡`)
- Modify: `tests/emoji_icon_baseline.txt`

**Interfaces:**
- Produces in `editor.rs`:
  ```rust
  pub(crate) fn dba_monitor_tab_title(conn_name: &str) -> String; // "{ICON_MONITOR_HEART} Monitor: {conn_name}"
  pub(crate) fn user_manager_tab_title(conn_name: &str) -> String; // "{ICON_ACCOUNT_GROUP} Users: {conn_name}"
  ```
  Used by `open_dba_monitor_tab`, `open_user_manager_tab` and `app_impl.rs:3106`.
- `DatabaseType::icon`:

  | Database | Icon |
  |---|---|
  | MySQL | `ICON_DOLPHIN` |
  | PostgreSQL | `ICON_ELEPHANT` |
  | SQLite | `ICON_FILE_DOCUMENT_OUTLINE` |
  | Redis | `ICON_MEMORY` |
  | MongoDB | `ICON_LEAF` |
  | ApiHttp | `ICON_PUBLIC` |
  | MsSQL | `ICON_STORAGE` (unchanged) |
  | Plugin | `ICON_EXTENSION` (unchanged) |

  The doc comment changes from "icon emoji" to "ikon dari egui_icons". Its callers at `sidebar_tree.rs:2454` and `dialog_backup_restore.rs:952` need no change.
- The AI placeholder becomes `"-- AI: Thinking...\n"`. It is SQL text in the editor buffer, where an icon codepoint would be pasted into the user's query. Removal is range-based (`placeholder_start..placeholder_end`), so the new length is handled.
- The editor menu items use `ICON_SEARCH` and `ICON_BOLT`. The execution pill uses `ICON_BOLT`. The drag ghost uses `ICON_PUSH_PIN` / `ICON_TAB`.

- [ ] **Step 1: Write failing tests** (in `editor.rs` tests and `models/enums.rs` tests):
  - `special_tab_titles_use_icon_font`: `dba_monitor_tab_title("pg")` ends with `"Monitor: pg"` and starts with `ICON_MONITOR_HEART.codepoint`; the same holds for users. Neither contains a char in the ratchet ranges.
  - `database_type_icons_are_icon_font`: for every `DatabaseType` variant except `Plugin(_)`, which is built with any name, `icon()` is in a Private Use Area range.
- [ ] **Step 2:** `cargo test --lib special_tab_titles database_type_icons` → FAIL.
- [ ] **Step 3:** Implement. `cargo test --lib session_restore` → PASS unchanged.
- [ ] **Step 4:** Lower the baselines for `editor.rs`, `app_impl.rs`, `models/enums.rs` and `style.rs` to the new counts (`print_emoji_baseline`). Visual check: the sidebar connection list (one connection per DB type) and a Monitor and a Users tab.
- [ ] **Step 5:** Commit `feat(ui): icon-font icons for monitor/users tabs, database types and editor actions`.

### Task 8: Sidebar connection and schema menus

**Files:**
- Modify: `src/window_egui/sidebar_tree.rs` (status suffixes at ~2463-2480: `⏳ Syncing…`, `⏳ Connecting…`, `❌ Failed`, `📦 n/m`; tooltip at ~2569/2604; context menus at ~2874-3272)
- Modify: `src/window_egui/schema_menus.rs`
- Modify: `tests/emoji_icon_baseline.txt`

**Interfaces:**
- Use the mapping table. Menu labels keep their text exactly: only the leading emoji changes, e.g. `"⚡ Reconnect"` → `format!("{} Reconnect", ICON_BOLT.codepoint)`. Palette and menu keys in `app_menu.rs` are separate strings and must not change.
- The error tooltip at ~2604 (`"Click ⚡ Reconnect or 🔧 Edit Connection"`) becomes plain text: `"Use Reconnect or Edit Connection from the context menu"`.

- [ ] **Step 1:** Run `cargo test --test ui_glyph_coverage` to record the current numbers.
- [ ] **Step 2:** Migrate both files. `sidebar_tree.rs` is large and other Wave 1 work may touch it: edit only the listed literals, and rebase before starting if `main` moved.
- [ ] **Step 3:** Lower both baselines; both should reach 0 or near 0 (log lines do not count). Any remaining count must be a deliberate non-icon use, explained in the baseline comment.
- [ ] **Step 4:** Visual check: right-click a connection, a database, a folder and a table.
- [ ] **Step 5:** Commit `feat(ui): icon-font icons in sidebar and schema context menus`.

### Task 9: DBA tools: User Manager and Process Monitor

**Files:**
- Modify: `src/user_manager.rs` (lines ~1937-3079: tab bar labels, toolbar buttons, role markers `👑`/`👤`/`🛡`, password reveal `👁`/`🔒`, permission presets `📖`/`✏`/`👑`/`❌`, `✖` clear buttons)
- Modify: `src/dba_monitor.rs` (:607-645, :1112-1114)
- Modify: `tests/emoji_icon_baseline.txt`

**Interfaces:**
- Role markers are drawn as `RichText::new(ICON_x.codepoint)` with the same colour they use today. `✖` clear-search buttons use the existing `style::ai_icon_button(ui, ICON_CLOSE.codepoint, "Clear search")`.
- Status lines with a coloured emoji prefix (e.g. `"⚠️ No user accounts retrieved."`, `"✅ {} processes retrieved"`) use `ICON_WARNING` / `ICON_CHECK_CIRCLE` coloured with `style::tone_color(ctx, Tone::Warning | Tone::Success)`, instead of the hard-coded `Color32::from_rgb(255, 180, 80)` at `user_manager.rs:2132`. Only colours on the lines this task touches change.

- [ ] **Step 1:** Record the current counts.
- [ ] **Step 2:** Migrate.
- [ ] **Step 3:** Lower both baselines.
- [ ] **Step 4:** Visual check: open Users on a MySQL or PostgreSQL connection (list, grants matrix, create user form) and Monitor (process list, blocker rows).
- [ ] **Step 5:** Commit `feat(ui): icon-font icons in user manager and process monitor`.

### Task 10: Data grid, inspector, pagination

**Files:**
- Modify: `src/data_table/render_data.rs`, `src/data_table/inspector.rs`, `src/data_table/grid_ui.rs`, `src/data_table/pagination.rs`, `src/data_table/filter_sort.rs`
- Modify: `tests/emoji_icon_baseline.txt`

**Interfaces:**
- Use the mapping table. Sort indicators `🔼`/`🔽` become `ICON_ARROW_DROP_UP` / `ICON_ARROW_DROP_DOWN`. `⊞`/`⊟` (expand/collapse in the inspector) are outside the ratchet ranges but are icons: replace them with `ICON_ADD_BOX` / `ICON_INDETERMINATE_CHECK_BOX` if both names exist (grep first), otherwise with `ICON_EXPAND_MORE` / `ICON_CHEVRON_RIGHT`, the pair already used for trees.
- Empty-result states in `render_data.rs` (`render_empty_select_result_state` :2498, `render_empty_or_status_state` :2564) use `style::empty_state` from Task 5 when their layout is the generic icon + title + subtitle. If they carry actions, they keep their layout and only swap the emoji.

- [ ] **Step 1:** Record the current counts.
- [ ] **Step 2:** Migrate.
- [ ] **Step 3:** Lower all five baselines.
- [ ] **Step 4:** Visual check: browse a table (sort, filter, pagination, cell inspector on JSON and image cells) and an empty result.
- [ ] **Step 5:** Commit `feat(ui): icon-font icons in data grid, inspector and pagination`. Then mark roadmap §3.1 item 11 as "*Sebagian (Wave 1E): token, satu kit widget, satu dialog konfirmasi, toast/tab/sidebar/DBA/grid tanpa emoji; sisa emoji dijaga ratchet `tests/emoji_icon_baseline.txt`.*" and run the full gates: `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features collab -- -D warnings`, `cargo fmt --all --check`, `cargo test`.

## Left for later waves (guarded, not forgotten)

- **Remaining emoji in about 40 files** (about 240 glyphs after Tasks 7-10), led by `dialog_backup_restore.rs`, `sync/ui_teams.rs`, `query_profiler/graph.rs`, `dialog_export_import_all.rs`, `render_dialogs.rs`, `sync/ui_collab.rs`, `dialog.rs`, `diagram_view.rs`, `sidebar_collection.rs`, `index_check.rs`, `dialog_copy_database.rs` and `editor_autocomplete_new.rs`. The ratchet keeps the count from growing. Each later batch is a task shaped like Task 8.
- **Mass colour migration** (about 1269 `Color32::from_rgb*`). This wave adds `Tone` and tokens and applies them only on lines it already touches. A colour ratchet like Task 1 is the next step, but the count inside `style.rs` (259, the palette itself) must be excluded first.
- **The rest of `http_client_widgets.rs`** (`render_tab_strip`, `CodeView`, `render_kv_table`, `match_ranges`, formatting helpers). These are HTTP- and code-specific and shared with `file_viewer_ui.rs`, not general kit widgets; moving them is churn without a consistency gain.
- **Ad hoc confirmations with extra content:**
  - `dba_monitor.rs:1690` (process details)
  - `render_dialogs.rs` drop database (uses `type_to_confirm`)
  - `schema_actions.rs:~1524` (dependents warning)
  - `git_graph_dialogs.rs:216/341`
  - `app_impl.rs:~3435/~3480`

  They need `ConfirmSpec` to take an extra-content closure, which is a separate design step. The `"Are you sure"` allowlist tracks the two that use that phrase.
- **About 111 ad hoc `egui::Window`s** switching to `render_modal_card` and `modal_window_frame`: a later wave.
- **`→ ● ▼ └ ─ ↑ ↓ ↵ ⇧` in text.** They render through the Hack fallback (verified), so they are typography, not icons, and are not touched.
- **`git_graph_text.rs` gitmoji and `i18n/tables.rs` translations.** These are data, not icons.
- **Toast action buttons** (§3.1 item 6). They belong to the notification work, not the design system.
