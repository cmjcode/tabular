# Wave 1D: Settings Search, Follow-System Theme, UI Scale, Welcome and What's New

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the app easier to set up and to come back to:
- one Preferences window you can search, and whose entries Search Everywhere also finds;
- a theme that follows the operating system's light/dark mode;
- an interface scale (Cmd+Plus / Cmd+Minus / Cmd+0 or a slider) that is kept across restarts;
- a Welcome tab for new users, a What's New page after an upgrade, and bundled user guides opened in the File Viewer's Markdown preview.

**Architecture:**
- Five new prefs follow the `auto_hide_menu_bar` / `show_status_bar` template in all 9 places (Task 1).
- Pure decision functions live next to their data and are unit-tested:
  - `AppTheme::for_system` and `clamp_ui_scale` in `src/config.rs`;
  - `window_theme` in `src/window_egui/style.rs`;
  - `reconcile_ui_scale` and `step_ui_scale` in a new `src/window_egui/ui_scale.rs`;
  - `settings_index::search`;
  - `in_app_docs::{should_show_whats_new, startup_page}`.
- Settings search uses a static index (`src/window_egui/settings_index.rs`). A source-scanning test keeps the index in step with the `section(`/`row(`/`toggle_row(`/`stacked(` labels the pages draw.
- User guides and What's New are Markdown embedded with `include_str!`. They are written to `<data dir>/help/<version>/` and opened with the existing `file_viewer_ui::open_path`, so no new Markdown renderer is needed.
- The Welcome tab is a new special tab state (`QueryTab::welcome_state`). It is added in every place that `security_audit_state` (the newest special tab) already appears. It is never written to `session.json`.
- Every button and menu entry runs through `editor::execute_command`.

**Tech Stack:** Rust 2024, eframe/egui 0.36 (`Context::system_theme`, `Context::zoom_factor`/`set_zoom_factor`, `ViewportCommand::SetTheme(SystemTheme::SystemDefault)`), `egui_icons`, `egui_commonmark` (through the File Viewer), `semver`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.1 item 10 ("Settings tunggal dengan pencarian, tema ikut sistem, skala UI tersimpan") and item 12 ("Welcome tab dan What's New; dokumentasi dalam aplikasi lewat File Viewer Markdown"). Task 5 also covers the "settings" source of item 5 (Search Everywhere), which Wave 1B left out.

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings, the settings index and the bundled Markdown are in English (`tests/ui_english_strings.rs`).
- Icons come from `egui_icons::icons::ICON_*`. No emoji. Nothing from `MISSING_GLYPHS` (`tests/ui_glyph_coverage.rs`), so breadcrumbs use `" / "`, not `›`. These icons were checked to exist in `egui_icons 0.0.1`: `ICON_BRIGHTNESS_AUTO`, `ICON_ZOOM_IN`, `ICON_ZOOM_OUT`, `ICON_SEARCH`, `ICON_NEW_RELEASES`, `ICON_MENU_BOOK`, `ICON_HOME`, `ICON_STORAGE`, `ICON_FOLDER_OPEN`, `ICON_ROCKET_LAUNCH`, `ICON_CLOSE`, `ICON_KEYBOARD`, `ICON_DESCRIPTION`, `ICON_ADD`, `ICON_SOURCE`, `ICON_DATASET`, `ICON_AUTO_STORIES`, `ICON_SETTINGS`, `ICON_TUNE`.
- Every new user-facing action has a menu bar entry in `src/window_egui/app_menu.rs` (`MENUS`), a `PALETTE_COMMANDS` description and a handler in `run_extra_command`, so it is also a palette command. Wave 1B's test `every_view_menu_command_runs_instead_of_opening_a_table` must keep passing for the new `"View: ..."` keys.
- No network or database call from a render path. The Welcome tab reads only in-memory state (`t.connections`, `t.prefs_loaded`). Writing a bundled guide to the data dir is a small local file write done on click. It is the same kind of work as `file_viewer_ui::open_path`'s `read_head`.
- Never report a failed save as success. If a guide cannot be written, show `toasts.error`. A failed prefs save keeps going through `persist_notice::report` in `persist_prefs`.
- Gates: `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` (format each touched file with `rustfmt --edition 2024 <file>`, not `cargo fmt -- <file>`), `cargo test`. No new `block_on` (`tests/no_block_on_in_ui.rs`).
- **A new pref is added in all 9 places**, as `show_status_bar` was in Wave 1B:
  1. the `AppPreferences` field (`src/config.rs`, with `#[serde(default...)]`);
  2. `impl Default for AppPreferences`;
  3. the default struct literal at the top of `ConfigStore::load` (the `let mut prefs = AppPreferences { ... }` before `SELECT key, value FROM preferences`);
  4. the parse arm in `apply_kv_pair`;
  5. the `entries` array in `ConfigStore::save`. It is `[(&str, &str); 43]` today; this plan adds 5 entries, so it becomes `; 48]`;
  6. the `AppPreferences { ... }` literal in `Tabular::persist_prefs` (`src/window_egui/app_impl.rs`);
  7. `Tabular::set_initial_prefs` (`src/window_egui/init.rs`);
  8. the `Tabular { ... }` field init from `fast_prefs` in `Tabular::new` (`src/window_egui/init.rs`, next to `show_status_bar: fast_prefs.show_status_bar`);
  9. the `Tabular` field (`src/window_egui/mod.rs`, next to `pub show_status_bar: bool`).
- **Merge notes:**
  - Another Wave 1 sub-plan may also grow the `entries` array. When rebasing, recount the array rather than trusting either number.
  - Wave 1C (`2026-12-18-wave-1c-project-home.md`) adds `QueryTab::project_home_state` in the same places that Task 7 adds `welcome_state`. Whichever lands second must add its field next to the other in every list: the `QueryTab` literals, `remember_closed_tab`, the `close_tab` reset, the plain-tab checks and the central-panel dispatch.

## Review Focus

1. **Following the OS theme does not lock the window to one appearance.** While following, `apply_theme` sends `ViewportCommand::SetTheme(SystemTheme::SystemDefault)`. If it sent `Dark`/`Light`, macOS would report the forced appearance back as the "system" theme, and the app would never switch again. Test: `window_theme_defers_to_os_when_following` (Task 2), plus a manual check on macOS (System Settings > Appearance, switched twice while the app is open).
2. **Changing the zoom with the keyboard is saved, and the app's own zoom request is not mistaken for a user change.** `set_zoom_factor` takes effect on the next pass, so the frame lag must not create a feedback loop. Test: `reconcile_ui_scale_handles_one_frame_lag` (Task 3).
3. **Every label drawn in Preferences can be found by search.** Test: `settings_index_covers_every_pref_label` (Task 4) scans the page sources, so a new row without an index entry fails CI.
4. **What's New opens once per upgrade, never on a fresh install, and Welcome never replaces a restored session.** Tests: `startup_page_rules` and `whats_new_only_after_upgrade` (Task 6/7).
5. **The Welcome tab is never saved as a session tab and is never mistaken for a plain query tab.** Test: `welcome_tab_is_not_a_session_or_plain_tab` (Task 7).
6. **New prefs survive JSON files written by older versions.** A `preferences.json` without the new keys loads with the documented defaults. Test: `wave_1d_prefs_default_when_missing_from_json` (Task 1).

---

### Task 1: Five new prefs, wired through all 9 places

**Files:**
- Modify: `src/config.rs` (field, `Default`, `ConfigStore::load` literal, `apply_kv_pair`, `ConfigStore::save` entries `43 → 48`, new helpers, tests)
- Modify: `src/window_egui/app_impl.rs` (`persist_prefs`)
- Modify: `src/window_egui/init.rs` (`set_initial_prefs`, `Tabular::new` field init)
- Modify: `src/window_egui/mod.rs` (`Tabular` fields)

**Interfaces:**
- Produces, in `src/config.rs`:
  ```rust
  impl AppTheme {
      /// Varian terang yang sah: Dark dipetakan ke Light.
      pub fn light_variant(self) -> AppTheme;
      /// Tema efektif saat mengikuti sistem.
      pub fn for_system(system_dark: bool, light: AppTheme) -> AppTheme; // dark → Dark, else light.light_variant()
  }
  pub const UI_SCALE_MIN: f32 = 0.75;
  pub const UI_SCALE_MAX: f32 = 2.0;
  /// NaN/inf → 1.0; dijepit ke [MIN, MAX]; dibulatkan ke kelipatan 0.05.
  pub fn clamp_ui_scale(v: f32) -> f32;
  ```
- The five prefs, place by place:

| # | Place | `follow_system_theme: bool` | `system_light_theme: AppTheme` | `ui_scale: f32` | `show_welcome_on_startup: bool` | `last_seen_version: String` |
|---|---|---|---|---|---|---|
| 1 | `AppPreferences` field | `#[serde(default)]` | `#[serde(default = "default_system_light_theme")]` (new fn → `AppTheme::Light`; `AppTheme::default()` is Dark, so a plain `default` is wrong) | `#[serde(default = "default_ui_scale")]` (new fn → `1.0`) | `#[serde(default = "default_true")]` | `#[serde(default)]` |
| 2 | `Default` | `false` | `default_system_light_theme()` | `default_ui_scale()` | `true` | `String::new()` |
| 3 | `ConfigStore::load` literal | `false` | `default_system_light_theme()` | `default_ui_scale()` | `true` | `String::new()` |
| 4 | `apply_kv_pair` arm | `v == "1"` | `v.parse().unwrap_or(AppTheme::Light).light_variant()` | `clamp_ui_scale(v.parse().unwrap_or(1.0))` | `v != "0"` | `v.trim().to_string()` |
| 5 | `save` entries | `if … {"1"} else {"0"}` | `prefs.system_light_theme.as_str()` | `&ui_scale_str` (a local `prefs.ui_scale.to_string()` before the array, like `ai_panel_width_str`) | `if … {"1"} else {"0"}` | `prefs.last_seen_version.as_str()` |
| 6 | `persist_prefs` | `self.follow_system_theme` | `self.system_light_theme` | `self.ui_scale` | `self.show_welcome_on_startup` | `self.last_seen_version.clone()` |
| 7 | `set_initial_prefs` | `self.follow_system_theme = prefs.follow_system_theme;` | `… = prefs.system_light_theme.light_variant();` | `… = crate::config::clamp_ui_scale(prefs.ui_scale);` | `… = prefs.show_welcome_on_startup;` | `… = prefs.last_seen_version.clone();` |
| 8 | `Tabular::new` init | `fast_prefs.follow_system_theme` | `fast_prefs.system_light_theme.light_variant()` | `crate::config::clamp_ui_scale(fast_prefs.ui_scale)` | `fast_prefs.show_welcome_on_startup` | `fast_prefs.last_seen_version.clone()` |
| 9 | `Tabular` field (`mod.rs`) | `pub follow_system_theme: bool` | `pub system_light_theme: crate::config::AppTheme` | `pub ui_scale: f32` | `pub show_welcome_on_startup: bool` | `pub last_seen_version: String` |

- Each field gets a short Indonesian doc comment in `AppPreferences` and in `Tabular`.
- `ConfigStore::save` stays a fixed-length array. Bump it to `[(&str, &str); 48]` and let the compiler confirm the count.

- [ ] **Step 1: Write failing tests** in the `#[cfg(test)] mod tests` of `src/config.rs`:
  - `wave_1d_prefs_round_trip_through_kv`: `preferences_from_kv([("follow_system_theme","1"),("system_light_theme","LIGHT_SOFT"),("ui_scale","1.25"),("show_welcome_on_startup","0"),("last_seen_version","1.17.0")])` gives the same five values. Then `("system_light_theme","DARK")` gives `Light`, and `("ui_scale","9")` gives `2.0`.
  - `wave_1d_prefs_default_when_missing_from_json`:
    1. Take `serde_json::to_value(AppPreferences::default())` and remove the five keys from the object.
    2. `from_value` it back.
    3. Assert `follow_system_theme == false`, `system_light_theme == AppTheme::Light`, `ui_scale == 1.0`, `show_welcome_on_startup == true` and `last_seen_version.is_empty()`.
  - `clamp_ui_scale_bounds_and_rounds`: `NaN → 1.0`, `0.1 → 0.75`, `3.0 → 2.0`, `1.12 → 1.1`, `1.13 → 1.15`.
  - `for_system_picks_dark_or_light_variant`: `(true, LightSoft) → Dark`, `(false, LightSoft) → LightSoft`, `(false, Dark) → Light`.
- [ ] **Step 2:** `cargo test --lib config::tests::wave_1d config::tests::clamp_ui_scale config::tests::for_system` → FAIL (does not compile).
- [ ] **Step 3:** Implement the helpers and the nine places for all five prefs.
- [ ] **Step 4:** Run the same tests → PASS. Also run `cargo test --lib set_initial_prefs` → PASS (existing `set_initial_prefs_mirrors_ai_settings`).
- [ ] **Step 5:** Commit `feat(prefs): follow-system theme, UI scale, welcome and last-seen version preferences`.

### Task 2: Theme follows the operating system

**Files:**
- Modify: `src/window_egui/style.rs` (`apply_theme` gains a `follow_system: bool` parameter; new `window_theme`)
- Modify: `src/window_egui/preferences.rs` (`apply_app_theme`, `render_pref_appearance` "Theme" section, the `apply_theme` call inside the Interface-mode handler, new `sync_system_theme`)
- Modify: `src/window_egui/app_impl.rs` (in `App::ui`, call `self.sync_system_theme(ctx)` just before the per-frame `style::apply_theme(ctx, self.app_theme, &metrics)` at ~4092, and pass `self.follow_system_theme`)
- Modify: `src/lib.rs` (`app_creator`: `initial_sys_theme` uses `window_theme(fast_prefs.theme, fast_prefs.follow_system_theme)`)

**Interfaces:**
- Produces:
  ```rust
  // style.rs
  /// Tema jendela OS: SystemDefault saat mengikuti sistem supaya macOS tetap
  /// melaporkan tampilan sistem yang sebenarnya.
  pub fn window_theme(theme: AppTheme, follow_system: bool) -> egui::SystemTheme;
  pub fn apply_theme(ctx: &egui::Context, theme: AppTheme, metrics: &DeviceUiMetrics, follow_system: bool);
  // preferences.rs (impl Tabular)
  pub(crate) fn sync_system_theme(&mut self, ctx: &egui::Context);
  ```
- `apply_theme` replaces its inline `match theme { Dark => SystemTheme::Dark, … }` with `window_theme(theme, follow_system)`. The `tabular_applied_viewport_theme` de-duplication stays as it is.
- `lib.rs` `app_creator` uses `window_egui::style::window_theme` (it is `pub` in a `pub(crate)`-visible module; widen the visibility if the compiler requires it) instead of its own `match`.
- `sync_system_theme` does nothing unless `self.follow_system_theme`. Otherwise:
  - When `ctx.system_theme()` is `Some(t)`, compute `AppTheme::for_system(t == egui::Theme::Dark, self.system_light_theme)`.
  - When the result differs from `self.app_theme`, set `self.app_theme` and, if `self.link_editor_theme`, set `self.advanced_editor.theme = linked_editor_theme(self.app_theme)`.
  - It does not mark prefs dirty, because the OS flipping should not write to disk. The next ordinary save stores the current effective theme in `theme`.
  - `None` (iOS/Android may not report a theme) leaves the theme unchanged.
- Appearance page, "Theme" section:
  - The first row is `toggle_row(ui, &mut self.follow_system_theme, "Match system appearance", Some("Use Dark when the system is dark and your light theme when it is light."))`. On change, call `self.sync_system_theme(&ctx)`, re-apply the theme and call `save_prefs_now()`.
  - While following, clicking the Dark card turns following off and applies Dark. Clicking a light card sets `system_light_theme`, then applies the theme through `sync_system_theme`.
  - Caption under the cards while following: `hint(ui, "Following the system. The light card you pick is used in light mode.")`.
  - The selected-card state shows `system_light_theme` for the light cards. The Dark card shows as selected only when following is off and the theme is Dark.
- Add a palette and menu command `"Preferences: Toggle Match System Appearance"` to the View menu, next to "Color Theme…". Its handler is in `run_extra_command`: it flips `follow_system_theme`, sets `prefs_dirty` and applies the theme on the next frame.

- [ ] **Step 1: Write failing tests** in `style.rs` `#[cfg(test)]`:
  - `window_theme_defers_to_os_when_following`: `window_theme(AppTheme::Dark, true) == SystemTheme::SystemDefault`, `window_theme(AppTheme::LightSoft, false) == SystemTheme::Light` and `window_theme(AppTheme::Dark, false) == SystemTheme::Dark`.
  - In `preferences.rs` tests: `sync_system_theme_is_noop_when_not_following`. Build `Tabular::new()` with `follow_system_theme = false` and `app_theme = Light`, create a fresh `egui::Context`, call `sync_system_theme`, and assert the theme is unchanged.
- [ ] **Step 2:** `cargo test --lib window_theme sync_system_theme` → FAIL.
- [ ] **Step 3:** Implement, update all three `apply_theme` callers (`preferences.rs` ~771 and ~844, `app_impl.rs` ~4092), add the menu entry, the palette entry and the handler.
- [ ] **Step 4:** Tests → PASS; `cargo test --test ui_english_strings --test ui_glyph_coverage` → PASS. Manual check on macOS:
  1. Turn on "Match system appearance".
  2. Switch System Settings > Appearance Dark → Light → Dark.
  3. The app and the title bar follow each switch.
  4. Restart and confirm the setting is kept.
- [ ] **Step 5:** Commit `feat(theme): follow the system light/dark appearance`.

### Task 3: Interface scale that persists

**Files:**
- Create: `src/window_egui/ui_scale.rs` (registered in `src/window_egui/mod.rs`)
- Modify: `src/window_egui/app_impl.rs` (in `App::ui`, call `ui_scale::tick(self, ctx)` once per frame before the panels, next to the theme call)
- Modify: `src/window_egui/preferences.rs` ("Interface" section: an "Interface scale" row)
- Modify: `src/window_egui/app_menu.rs` (View menu: `"View: Zoom In"`, `"View: Zoom Out"`, `"View: Actual Size"`, plus `PALETTE_COMMANDS` and handlers)
- Modify: `src/window_egui/mod.rs` + `init.rs` (non-pref fields `ui_scale_applied`, `ui_scale_settling`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, PartialEq)]
  pub(crate) enum ZoomStep { Apply(f32), Adopt(f32), Idle }
  /// `pref` = nilai preferensi, `applied` = nilai terakhir yang kita minta ke
  /// egui, `ctx_zoom` = `ctx.zoom_factor()` frame ini, `settling` = permintaan
  /// terakhir belum terlihat di `ctx_zoom` (`set_zoom_factor` berlaku di pass berikutnya).
  pub(crate) fn reconcile_ui_scale(pref: f32, applied: Option<f32>, ctx_zoom: f32, settling: bool) -> ZoomStep;
  pub(crate) fn step_ui_scale(current: f32, steps: i32) -> f32; // ±0.1 per step, via clamp_ui_scale
  pub(crate) fn tick(t: &mut Tabular, ctx: &egui::Context);
  ```
- Rules for `reconcile_ui_scale`, checked in this order (`≈` means `|a-b| < 0.001`):
  1. `applied` is `None` or not `≈ pref` → `Apply(clamp_ui_scale(pref))`. The pref changed (startup, slider, menu), so the app asks egui for it.
  2. `ctx_zoom ≈ applied` → `Idle`.
  3. `settling` → `Idle`. egui has not applied our last request yet, so a different `ctx_zoom` is not a user change.
  4. Otherwise → `Adopt(clamp_ui_scale(ctx_zoom))`. egui's built-in Cmd+Plus/Minus/0 (`Options::zoom_with_keyboard`, still on) changed the zoom.
- The non-pref fields `ui_scale_applied: Option<f32>` and `ui_scale_settling: bool` live on `Tabular`, initialised in `init.rs` to `None` and `false`. `tick` clears `ui_scale_settling` on the first frame where `ctx_zoom ≈ applied`.
- `tick` actions:
  - `Apply(v)`: `ctx.set_zoom_factor(v)`, `t.ui_scale = v`, `t.ui_scale_applied = Some(v)`, settling on.
  - `Adopt(v)`: `t.ui_scale = v` and `applied = Some(v)`. If `v` differs from `ctx_zoom` (it was clamped), call `set_zoom_factor(v)` and turn settling on. Then debounce the save: `t.prefs_save_due = Some(Instant::now() + PREFS_SAVE_DEBOUNCE)`, the same as the AI panel width.
- Menu handlers set `t.ui_scale = step_ui_scale(t.ui_scale, ±1)` or `1.0` and set `prefs_dirty = true`. `tick` applies the change on the next frame. The handlers do not need a `Context`.
- The Preferences row "Interface scale", with the hint "Also Cmd+Plus, Cmd+Minus and Cmd+0":
  - an `egui::Slider::new(&mut pct, 75..=200).suffix("%").step_by(5.0)`, mapped to `ui_scale`;
  - a "Reset" button, shown when `ui_scale != 1.0`.
  - On change, call `save_prefs_now()`.
- The Diagram tab keeps its own Cmd+Plus handling (`diagram_view.rs:1316` consumes the key before egui's end-of-frame zoom). This is intended: inside a diagram, Cmd+Plus zooms the diagram.

- [ ] **Step 1: Write failing tests** in `ui_scale.rs`:
  - `reconcile_applies_pref_first`: `(1.25, None, 1.0, false) → Apply(1.25)`, and `(1.25, Some(1.0), 1.0, false) → Apply(1.25)`.
  - `reconcile_ui_scale_handles_one_frame_lag`: `(1.25, Some(1.25), 1.0, true) → Idle` (egui has not caught up yet), and `(1.25, Some(1.25), 1.25, false) → Idle`.
  - `reconcile_adopts_keyboard_zoom`: `(1.0, Some(1.0), 1.1, false) → Adopt(1.1)`, and `(1.0, Some(1.0), 4.0, false) → Adopt(2.0)`.
  - `step_ui_scale_clamps`: `step(1.0, 1) == 1.1`, `step(2.0, 1) == 2.0`, `step(0.8, -1) == 0.75`.
- [ ] **Step 2:** `cargo test --lib ui_scale` → FAIL.
- [ ] **Step 3:** Implement the module, the Preferences row, the three menu entries, the `PALETTE_COMMANDS` descriptions ("Make the interface larger", "Make the interface smaller", "Reset the interface scale to 100%") and the handlers.
- [ ] **Step 4:** Tests → PASS. Run `cargo test --lib every_view_menu_command` → PASS (Wave 1B guard). Manual check:
  1. Press Cmd+Plus twice and restart → the app opens at 120%.
  2. Check the title-bar traffic lights stay centred (`window_chrome` already reads `ctx.zoom_factor()`).
- [ ] **Step 5:** Commit `feat(ui): remember the interface scale; View zoom commands`.

### Task 4: Searchable Preferences

**Files:**
- Create: `src/window_egui/settings_index.rs` (registered in `mod.rs`)
- Modify: `src/window_egui/preferences.rs`:
  - `render_settings_dialog`: a search field above the nav list; a results list replaces the nav while the query is not empty;
  - `section`: scrolls to and highlights the target;
  - `row`: scrolls to and highlights the target, which also covers `toggle_row`.
- Modify: `src/window_egui/mod.rs` (fields `pub settings_search: String`, `pub settings_search_target: Option<settings_index::SettingTarget>`, `pub settings_search_focus: bool`; init in `init.rs`)
- Modify: `src/window_egui/app_menu.rs` (Edit menu, after "Preferences…": `"Preferences: Search Settings"`)

**Interfaces:**
- Produces:
  ```rust
  pub(crate) struct SettingEntry {
      pub tab: PrefTab,
      pub section: &'static str,   // judul section persis seperti di `section(ui, "...")`
      pub label: &'static str,     // label baris persis; "" = seluruh section
      pub keywords: &'static str,  // sinonim, Inggris, dipisah spasi
  }
  pub(crate) const SETTINGS: &[SettingEntry];
  #[derive(Clone, Debug, PartialEq)]
  pub(crate) struct SettingTarget { pub tab: PrefTab, pub section: &'static str, pub label: &'static str, pub since: std::time::Instant }
  /// Semua kata kueri harus cocok (tanpa beda huruf besar) di label, section,
  /// label tab, atau keywords. Urutan: awalan label, label memuat, section,
  /// keywords; lalu urutan `SETTINGS`. Maks 50.
  pub(crate) fn search(query: &str) -> Vec<&'static SettingEntry>;
  /// Dipanggil `section`/`row`: true bila judul/label ini target pencarian
  /// yang masih aktif (≤ 1.5 s); juga mengembalikan apakah harus di-scroll.
  pub(crate) fn highlight_for(ctx: &egui::Context, section: &str, label: &str) -> Option<bool>;
  pub(crate) fn open_settings_at(t: &mut Tabular, entry: &SettingEntry);
  ```
- The highlight is passed to the free helpers through `ctx.data_mut(|d| d.insert_temp(Id::new("settings_search_target"), …))`, because `section`/`row` do not receive `&Tabular`. `render_settings_dialog` writes it each frame from `settings_search_target`. A helper scrolls once (`ui.scroll_to_rect(rect, Some(egui::Align::Center))`) and paints a 1.5 px accent stroke (`style::theme_accent`) that fades out over 1.5 s, then requests repaints until it is done.
- Index content:
  - One entry per `section(...)` title and per `row`/`toggle_row`/`stacked` label in `preferences.rs`, `git_prefs.rs`, `shell_command_ui.rs`, `engram_settings.rs`, `ai_cli_settings.rs`, `ai_mcp_ui.rs` and `src/sync/ui_login.rs`. That is about 130 entries today (counted by grep: 58 + 29 + 6 + 9 + 19 + 6 call sites).
  - Plus the Task 2/3 rows.
  - Labels that are built at runtime (non-literal) are covered by their section entry.
- Search UI:
  - A `TextEdit::singleline(&mut self.settings_search)` with the hint "Search settings" and a leading `ICON_SEARCH` label, at the top of the nav column. It gets focus when `settings_search_focus` is set.
  - Esc clears the query.
  - Each result row shows the label (or the section when the label is empty) and, muted underneath, `"{tab label} / {section}"`.
  - Clicking a result calls `open_settings_at`, which sets the tab and the target and clears the query.
  - With no results the list shows `hint(ui, "No settings match")`.
  - The selected nav tab is unchanged until a result is clicked.
- `"Preferences: Search Settings"` opens the window with `settings_search_focus = true`.

- [ ] **Step 1: Write failing tests** in `settings_index.rs`:
  - `search_matches_all_terms_case_insensitive`: `search("menu bar")` contains the "Auto-hide menu bar" entry; `search("xyzzy")` is empty.
  - `search_ranks_label_prefix_first`: the first result of `search("interface")` has a label starting with "Interface".
  - `settings_index_covers_every_pref_label`:
    1. For each listed source file, `include_str!` it.
    2. Find calls of `section(`, `row(`, `toggle_row(` and `stacked(` that are preceded by a non-identifier character.
    3. Take the first `"…"` string literal within the call (skip the `ui,` and `&mut …,` arguments; stop at the first `|` or `{`). Literals containing `{` (format strings) are skipped.
    4. Assert that each literal is the `label` or `section` of some `SETTINGS` entry. A small `IGNORED: &[&str]` covers deliberate exceptions, each with a comment explaining why.
  - `index_entries_point_at_visible_tabs`: every `entry.tab` is in `PrefTab::visible()` or is `PrefTab::Update`/`PrefTab::CommandLine` (platform-gated tabs).
- [ ] **Step 2:** `cargo test --lib settings_index` → FAIL.
- [ ] **Step 3:** Implement the index (write the entries with the coverage test as a checklist), the search UI, the highlight and the menu command.
- [ ] **Step 4:** Tests → PASS; `cargo test --test ui_english_strings --test ui_glyph_coverage` → PASS.
- [ ] **Step 5:** Commit `feat(settings): search all preferences and jump to the matching row`.

### Task 5: Settings in Search Everywhere

**Depends on:** Task 4 and Wave 1B Task 6 (committed as `ca2fab7`, which added `GitRepo`/`TestSuite`/`Comparison`). Follow that commit's pattern.

**Files:**
- Modify: `src/quick_open.rs`

**Interfaces:**
- Produces:
  - `QuickOpenKind::Setting`: label `"Setting"`, icon `ICON_SETTINGS`, with a ranking weight next to `Comparison`.
  - `fn setting_items() -> Vec<QuickOpenItem>` built from `settings_index::SETTINGS`, with ids `setting:<index in SETTINGS>`. The title is the label (or the section); the subtitle is `"{tab label} / {section}"`. `title_lower` includes the keywords.
  - `load_all_quick_open_items` appends `setting_items()`. It is static data, so there is no I/O.
  - `execute_quick_open_item`: `Setting` → `settings_index::open_settings_at(t, &SETTINGS[i])`.
  - `parse_query_prefix`: `"set:"` and `"@settings "` filter to `Setting`.

- [ ] **Step 1: Write failing tests:**
  - `setting_items_cover_index`: `setting_items().len() == SETTINGS.len()`, and every id starts with `setting:`.
  - `prefix_filters_settings`: `parse_query_prefix("set: scale")` → `(Some(QuickOpenKind::Setting), "scale")`.
- [ ] **Step 2:** `cargo test --lib quick_open` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(search): find preferences in quick open`.

### Task 6: In-app guides and What's New

**Files:**
- Create: `src/in_app_docs.rs` (headless; `pub mod in_app_docs;` in `src/lib.rs`)
- Create: `docs/WHATS_NEW.md` (English, newest version first, `## 1.18.0` style headings; start with the current `VERSION`, 1.18.0, and summarise Wave 1A/1B/1D)
- Create: `docs/USER_GUIDE.md` (English index: one paragraph per bundled guide, which tells the reader where to find it in the app, e.g. "Help > Welcome, Learn section")
- Modify: `src/window_egui/app_menu.rs` (Help menu, before "Documentation": `"Help: What's New"`, `"Help: User Guide"`; plus `PALETTE_COMMANDS` and handlers)

**Interfaces:**
- Produces:
  ```rust
  pub struct Guide { pub file: &'static str, pub title: &'static str, pub body: &'static str }
  /// Panduan yang dibundel; `body` dari include_str!("../docs/<file>").
  pub const GUIDES: &[Guide];
  pub const WHATS_NEW: Guide;  // docs/WHATS_NEW.md
  pub const USER_GUIDE: Guide; // docs/USER_GUIDE.md
  /// `<data dir>/help/<CARGO_PKG_VERSION>/`.
  pub fn help_dir() -> std::path::PathBuf;
  /// Tulis `guide` ke `dir` bila belum ada atau isinya berbeda (tulis ke
  /// file .tmp lalu rename). Mengembalikan path file.
  pub fn materialize(dir: &std::path::Path, guide: &Guide) -> Result<std::path::PathBuf, String>;
  /// true bila `last_seen` versi semver yang sah dan lebih lama dari `current`.
  pub fn should_show_whats_new(last_seen: &str, current: &str) -> bool;
  ```
- `GUIDES` holds these user-facing docs, which were checked to be English (about 180 KB in total): `FILE_VIEWER.md`, `PROJECTS.md`, `GIT_CLIENT.md`, `DATA_TRANSFER.md`, `HTTP_API_REPOSITORY.md`, `QUERY_DIAGNOSTICS.md`, `SECURITY_AUDIT.md`, `HISTORY_HARNESS.md`, `REPO_SETUP.md`, `BACKUP_RESTORE.md`, `DBA_MONITORING.md`, `PLATFORM_INTEGRATION.md`, `MCP.md`. Each title is the doc's first `# ` heading.
- A shared helper `pub(crate) fn open_guide(t: &mut Tabular, guide: &Guide)` lives in the new `src/window_egui/welcome_ui.rs` (created here, extended in Task 7). It calls `materialize(&help_dir(), guide)`, then `file_viewer_ui::open_path`. On `Err`, it calls `t.toasts.error(format!("Could not open {}: {e}", guide.title))`.
- Handlers: `"Help: What's New"` → `open_guide(t, &WHATS_NEW)`; `"Help: User Guide"` → `open_guide(t, &USER_GUIDE)`.
- Old version folders under `help/` are left alone. They are small, and cleaning them up is not in scope.
- Relative links between guides open through `egui_commonmark` / `ctx.open_url`, not inside the app. `USER_GUIDE.md` therefore points readers to the Welcome tab's Learn list instead of linking to the files.

- [ ] **Step 1: Write failing tests** in `in_app_docs.rs`:
  - `whats_new_only_after_upgrade`: `("", "1.18.0") → false`, `("garbage", "1.18.0") → false`, `("1.17.2", "1.18.0") → true`, `("1.18.0", "1.18.0") → false`, `("1.19.0", "1.18.0") → false`.
  - `materialize_writes_once_and_rewrites_changed_file`:
    1. Use a temp dir and a fake `Guide`.
    2. Call `materialize` twice; the second call does not change the mtime.
    3. Overwrite the file with other text; `materialize` restores the bundled body.
  - `whats_new_top_heading_is_not_newer_than_the_app`: the first `## ` heading of `WHATS_NEW.body` parses as semver and is `<= CARGO_PKG_VERSION`. It is not required to be equal, so a version bump in `release.sh` never breaks CI. The release checklist note goes into `docs/WHATS_NEW.md`'s own header comment.
  - `guides_have_titles`: every `GUIDES` entry has a non-empty `title` that equals its body's first `# ` heading.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → FAIL.
- [ ] **Step 3:** Implement, write the two Markdown files, and add the menu entries, palette entries and handlers.
- [ ] **Step 4:** Tests → PASS; `cargo test --test ui_english_strings` → PASS. Manual check: Help > What's New opens a Markdown tab with the preview.
- [ ] **Step 5:** Commit `feat(help): bundled user guides and What's New opened in the File Viewer`.

### Task 7: Welcome tab and the startup page

**Files:**
- Modify: `src/window_egui/welcome_ui.rs` (from Task 6: tab state, renderer, startup tick; registered in `mod.rs`)
- Modify: `src/models/structs.rs` (`QueryTab::welcome_state: Option<crate::window_egui::welcome_ui::WelcomeTabState>` and `welcome_state: None` in its default constructor at ~3315)
- Modify: `src/editor.rs`:
  - the `create_new_tab` literal (~98);
  - `remember_closed_tab`'s `special` list (~297);
  - the last-tab reset in `close_tab` (~431);
  - the plain-tab check (~839).
- Modify: `src/sidebar_query.rs` (`QueryTab` literal ~573)
- Modify: `src/session_restore.rs`:
  - `is_plain_query_tab` (~135) requires `welcome_state.is_none()`;
  - `tab_kind` returns `Err(())` for a Welcome tab, so it is never saved;
  - extract `pub(crate) fn is_untouched_start(t: &Tabular) -> bool` from the inline check in `restore_on_startup`.
- Modify: `src/window_egui/app_impl.rs`:
  - central-panel dispatch: a Welcome branch next to the File Viewer branch at ~3386, which sets `rendered_compare = true`;
  - in `App::ui`, call `welcome_ui::startup_tick(self)` right after `crate::session_restore::restore_on_startup(self, ctx)` (~5457).
- Modify: `src/window_egui/app_menu.rs`:
  - Help menu, first item: `"Help: Welcome"`;
  - Database menu: `"Database: Add Sample Database"` (→ existing `Tabular::add_sample_database`, which the Welcome page uses);
  - plus `PALETTE_COMMANDS` and handlers.
- Modify: `src/window_egui/preferences.rs` (Appearance > Interface: `toggle_row(…, &mut self.show_welcome_on_startup, "Show Welcome on startup", Some("Open the Welcome tab when there is no previous session to restore."))`, plus its settings-index entry)
- Modify: `AGENTS.md` (Layout table: one row "Welcome / in-app help": `src/window_egui/welcome_ui.rs`, `src/in_app_docs.rs`, `docs/WHATS_NEW.md`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default)]
  pub struct WelcomeTabState;
  #[derive(Debug, PartialEq)]
  pub(crate) enum StartupPage { Nothing, Welcome, WhatsNew }
  /// `existing_user`: sudah ada koneksi tersimpan (membedakan upgrade dari
  /// instalasi baru saat `last_seen` masih kosong).
  pub(crate) fn startup_page(show_welcome: bool, last_seen: &str, current: &str,
                             untouched_start: bool, existing_user: bool) -> StartupPage;
  pub(crate) const START_ACTIONS: &[(&str /* label */, &str /* icon */, &str /* command key */)];
  pub(crate) fn open_welcome(t: &mut Tabular);       // aktifkan tab Welcome yang ada atau buat baru
  pub(crate) fn startup_tick(t: &mut Tabular);       // sekali per sesi
  pub(crate) fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui);
  ```
  Plus a non-pref field `pub startup_page_done: bool` on `Tabular`, set to `false` in `init.rs`.
- `startup_page` rules:
  1. If `should_show_whats_new(last_seen, current)`, or `last_seen` is empty and `existing_user`, → `WhatsNew`.
  2. Else if `show_welcome && untouched_start` → `Welcome`.
  3. Else → `Nothing`.
- `startup_tick` waits until `t.prefs_loaded && t.session_restore_done`. It then runs once (`startup_page_done`):
  1. Note `blank = editor::find_initial_blank_tab(t)`.
  2. Open the chosen page (`open_guide(t, &WHATS_NEW)` or `open_welcome(t)`).
  3. If `blank` was `Some(i)` and a tab was opened, `editor::close_tab(t, i)`.
  4. If `t.last_seen_version != CARGO_PKG_VERSION`, set it and set `t.prefs_dirty = true`.
- `START_ACTIONS` (label, icon, existing command key):
  - "New Connection", `ICON_ADD`, `"Database: New Connection"`;
  - "Try the Sample Database", `ICON_DATASET`, `"Database: Add Sample Database"`;
  - "New Query", `ICON_DESCRIPTION`, `"Query: New Tab"`;
  - "Open File", `ICON_FOLDER_OPEN`, `"File: Open File..."`;
  - "Set Up from Git Folder", `ICON_SOURCE`, `"Project: Set Up from Git Folder"`;
  - "Keyboard Shortcuts", `ICON_KEYBOARD`, `"Help: Keyboard Shortcuts"`;
  - "Preferences", `ICON_TUNE`, `"Preferences: Settings"`.
- Welcome page layout, in a centred column with a max width of 880:
  - A heading "Welcome to Tabular" and a muted line `"Version {CARGO_PKG_VERSION}"`.
  - **Start**: a grid of `START_ACTIONS` buttons (each calls `editor::execute_command(t, key)`).
  - **Recent connections**: up to 6 from `t.connections` (in memory, no DB). A click calls `editor::create_new_tab_with_connection(t, name, String::new(), Some(id))`. Hidden when there are no connections.
  - **Learn**: "What's New" plus one button per `in_app_docs::GUIDES` entry, each through `open_guide`. "Online documentation" runs `"Help: Documentation"`.
  - **Footer**: a `toggle_row` "Show Welcome on startup" bound to `show_welcome_on_startup` (sets `prefs_dirty` on change).
- The tab title is "Welcome" and the tab-bar icon is `ICON_HOME`. If the tab bar picks icons per state, add the branch there (grep for `file_viewer_state.is_some()` in the tab-bar renderer).

- [ ] **Step 1: Write failing tests:**
  - `startup_page_rules` (`welcome_ui.rs`):
    - `(true, "", "1.18.0", true, false) → Welcome`
    - `(false, "", "1.18.0", true, false) → Nothing`
    - `(true, "", "1.18.0", true, true) → WhatsNew`
    - `(true, "1.17.0", "1.18.0", false, true) → WhatsNew`
    - `(true, "1.18.0", "1.18.0", false, true) → Nothing`, because a restored session is never replaced.
  - `start_actions_are_real_commands`: every key in `START_ACTIONS` is in `app_menu::command_keys()`.
  - `welcome_tab_is_not_a_session_or_plain_tab` (`session_restore.rs` tests): a `QueryTab` with `welcome_state: Some(..)` gives `tab_kind(&tab) == Err(())` and `!is_plain_query_tab(&tab)`.
  - `open_welcome_reuses_existing_tab`: on `Tabular::new()`, `open_welcome` twice leaves exactly one tab with `welcome_state.is_some()`.
- [ ] **Step 2:** `cargo test --lib startup_page start_actions welcome_tab open_welcome` → FAIL.
- [ ] **Step 3:** Implement. Mirror every `security_audit_state` occurrence (`grep -rn security_audit_state src`) for `welcome_state`, then add the dispatch branch, the startup tick, the menu entries, the Preferences toggle and the AGENTS.md row.
- [ ] **Step 4:**
  - Tests → PASS.
  - Full gates: `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` → all pass. `perf_big_document` can fail under full-suite load; rerun it alone before calling it a regression.
  - Manual check with a scratch `HOME` and `TABULAR_DATA_DIR`:
    1. The first launch shows Welcome.
    2. Set `last_seen_version` to `1.17.0` in `preferences.json` and relaunch → What's New opens once.
    3. A relaunch with tabs open restores the session without Welcome.
- [ ] **Step 5:** Commit `feat(ui): Welcome tab and What's New on first launch after an upgrade`. Then mark items 10 and 12 of §3.1 in the roadmap as done in Wave 1D, and add "settings" to item 5's note.

---

## Left out (and why)

- **Moving Agent Access (MCP) into Preferences.** It is an access-control window with its own approval queue (`agent_access_ui.rs`), not a preference page. Engram is already a Preferences section (Tools > Engram Memory opens `PrefTab::AiAssistant`). Merging Agent Access would change the security UX, so it needs its own decision.
- **Retiring the separate "Color Theme…" picker** (`editor::render_theme_selector`, `"Preferences: Color Theme"`). It duplicates the Editor page, but it is a palette quick-pick that people use. Leave it until the design-system pass (§3.1 item 11).
- **New keymap actions for zoom.** egui's built-in Cmd+Plus/Minus/0 already work and run at the end of the frame, after the Diagram view's own handling. Adding `keymap::Action` entries would touch the keymap conflict tests owned by Wave 1B. The View menu commands cover discoverability.
- **Link navigation between guides inside the app.** `egui_commonmark` sends links to `ctx.open_url`. Opening `*.md` links in a File Viewer tab needs a hook in `file_viewer_ui::render_markdown` and is a separate change.
- **Showing GitHub release notes in What's New.** `self_update` already fetches `release_notes`, but that is a network call. The bundled `docs/WHATS_NEW.md` works offline and in App Store builds.
- **Restoring the Welcome tab from `session.json`.** It is reopened by the startup rule instead. Adding a `SessionTabKind` variant would make older builds fail to read a newer session file.
