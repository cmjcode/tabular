# macOS Integrated Title Bar Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** On macOS, remove the separate grey title bar and put the traffic lights (close, minimize, zoom) inside Tabular's own top row, the menu bar, the way ZapFast does (screenshot: the buttons sit in the app's header, not above it).

**Architecture:** The window opens with a full-size content view and a hidden, transparent title bar (`with_fullsize_content_view(true)`, `with_titlebar_shown(false)`, `with_title_shown(false)`). Each frame, a small AppKit layer moves the three standard window buttons so they are centred vertically in Tabular's 38-point header and measures how much room they take. The menu bar panel becomes that header on macOS: it is 38 points tall, starts after the buttons, and its empty space drags the window. A double-click on that space does what System Settings says (zoom, minimize or nothing). The approach is ported from `fastframe-titlebar` v0.19.0 (MIT, github.com/crmne/fastframe, used by ZapFast), cut down to macOS only. We do not add it as a dependency because it needs egui 0.38 and a forked egui, and Tabular uses eframe 0.36.

**Tech Stack:** Rust, eframe/egui 0.36, `objc2` 0.6, `objc2-app-kit` 0.3, `objc2-foundation` 0.3, `block2` 0.6, `raw-window-handle` 0.6 (all already in `Cargo.lock` through eframe/winit; no second objc2 tree).

**Spec:** No separate spec. The user's request (2026-12-11): "Tabular should get a header like ZapFast's, native-looking on macOS" plus the screenshot (traffic lights inside the app header). Reference source: `crmne/fastframe@v0.19.0` `crates/fastframe-titlebar/src/{macos.rs,macos/appkit.rs,lib.rs}` (`align`, `button_origin`, `spacing`, `parse_double_click`, `record_presses`, `title_bar_press`, `drag`), and `crmne/zapfast` `src/main.rs:683-692,871`, `src/ui/mod.rs:860-930`.

## Global Constraints

- macOS only. On Windows, Linux, iOS and Android, window options and the menu bar behave exactly as they do today (no flag changes, same panel, same auto-hide overlay).
- Must compile on iOS/Android: anything that touches AppKit sits under `#[cfg(target_os = "macos")]`; pure functions compile everywhere so CI runs their tests on ubuntu.
- Header height: `HEADER_HEIGHT = 38.0` egui points. It scales with egui's zoom; the traffic-light inset does not (AppKit buttons do not zoom).
- Fallback width of the traffic lights before measurement: `84.0` AppKit points; close-button left edge `16.0`; margin after the zoom button `14.0`; fallback button spacing `20.0` (macOS 26+ uses 23, read from AppKit).
- Only the root viewport is aligned. Child viewports and egui windows are left alone.
- No new crates beyond adding `objc2-app-kit = "0.3"` and `raw-window-handle = "0.6"` to the existing `[target.'cfg(target_os = "macos")'.dependencies]` block, both at the versions already in `Cargo.lock`. Do not add a second objc2 tree.
- Code comments in Bahasa Indonesia; UI strings in English; no emoji/Unicode glyph icons (`tests/ui_glyph_coverage.rs`, `tests/ui_english_strings.rs`).
- MIT attribution: the ported module's top doc comment names `fastframe-titlebar` (Copyright (c) Carmine Paolino, MIT) and links the repo.
- Gates: `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` (format single files with `rustfmt`, not `cargo fmt -- file`), `cargo test --lib window_chrome::`.

## Review Focus

1. **Full screen:** the traffic lights disappear, so the inset must drop to 0 and the menus must start at the left edge. Nothing tries to move the buttons, and dragging does nothing. Test: `inset_is_zero_in_full_screen` (Task 1).
2. **Clicking a menu (File, Edit, ...) or the Pin/Auto-hide button must open it, not drag the window.** The drag area is registered before the menu widgets so egui hands their hits to the widgets. Manual check in Task 3, step 6.
3. **Auto-hide menu bar on macOS:** the row cannot disappear, because the traffic lights need it. With auto-hide on, the 38-point header stays as an empty, draggable strip, and the menus appear inside it on reveal (hover at the top, Alt, F10). They are not shown as an overlay at y=0 that would cover the buttons. Test: `header_shows_menus` cases (Task 3).
4. **macOS 26+ button spacing (23 points) and egui zoom ≠ 1:** the buttons keep AppKit's spacing, and the inset shrinks by the zoom factor. Tests: `spacing_follows_appkit`, `inset_ignores_egui_zoom` (Task 1).
5. **Force Touch trackpads:** `ViewportCommand::StartDrag` passes winit's `currentEvent`, which is often a pressure event, so the drag silently fails. Drag from the recorded mouse-down instead (Task 2). Test: `a_kept_press_is_used_once` (Task 2).

---

## File Structure

| File | Responsibility |
|---|---|
| Create `src/window_chrome/mod.rs` | Platform-neutral header geometry and the public API the GUI calls: `HEADER_HEIGHT`, `integrated_title_bar()`, `apply_viewport()`, `traffic_light_inset()`, `align_traffic_lights()`, `drag_area()`, plus the pure helpers and their tests |
| Create `src/window_chrome/appkit.rs` | `#[cfg(target_os = "macos")]` FFI: move the buttons, read the double-click defaults, record mouse-downs, perform the drag/zoom/minimize |
| Modify `src/lib.rs` | `pub mod window_chrome;`; `build_native_options()` calls `window_chrome::apply_viewport` |
| Modify `Cargo.toml` (macOS deps block ~line 197) | add `objc2-app-kit`, `raw-window-handle`; add `NSUserDefaults`, `NSGeometry` features to `objc2-foundation` |
| Modify `src/window_egui/app_impl.rs:4401` | use `frame`; call `align_traffic_lights` once per frame |
| Modify `src/window_egui/app_menu.rs:311-394` | macOS header branch of `render_app_menu_bar` and `render_menu_bar_content` |
| Modify `AGENTS.md` (Layout table) | one row for the title bar |

---

### Task 1: Header geometry (pure, cross-platform)

**Files:**
- Create: `src/window_chrome/mod.rs`
- Modify: `src/lib.rs` (module list, in alphabetical position; `build_native_options` at ~line 422)

**Interfaces:**
- Produces (all in `crate::window_chrome`):
  - `pub const HEADER_HEIGHT: f32 = 38.0;`
  - `pub const TRAFFIC_LIGHTS_WIDTH: f32 = 84.0;`
  - `pub fn integrated_title_bar() -> bool`: `cfg!(target_os = "macos")`
  - `pub fn apply_viewport(viewport: egui::ViewportBuilder) -> egui::ViewportBuilder`: on macOS adds `.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false)`; elsewhere returns it unchanged
  - `pub fn traffic_light_inset(ctx: &egui::Context) -> f32`, built on `fn inset(on_macos: bool, fullscreen: bool, zoom: f32, width: f32) -> f32`
  - `pub fn header_height(ctx: &egui::Context) -> f32`: `snap_bar_height(HEADER_HEIGHT, ctx.zoom_factor())`
  - `fn snap_bar_height(bar: f32, zoom: f32) -> f32`: the height adjusted so the room above and below the 14-point buttons is a whole number of points (`room = ((bar*zoom - 14)/2).round().max(0)`, result `(2*room + 14)/zoom`)
  - `pub(crate) fn button_origin(index: usize, left: f64, bar: f64, button_height: f64, spacing: f64) -> (f64, f64)` → `(left + index*spacing, (bar - button_height)/2)`
  - `pub(crate) fn spacing(close: Option<f64>, minimize: Option<f64>) -> f64`: `minimize - close` when `minimize > close`, else `20.0`
  - `pub(crate) fn record_measured_width(zoom_right: f64)`: stores `zoom_right + 14.0` in a `static AtomicU32` (f32 bits); `fn width() -> f32` reads it, falling back to `TRAFFIC_LIGHTS_WIDTH`
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub(crate) enum DoubleClick { Zoom, Fill, Minimize, Nothing }`
  - `pub(crate) fn parse_double_click(action: Option<&str>, legacy_minimize: bool) -> DoubleClick`: `"Maximize"→Zoom`, `"Fill"→Fill`, `"Minimize"→Minimize`, other `Some(_)→Nothing`, `None` → `Minimize` if legacy else `Zoom`

- [ ] **Step 1: Write the failing tests** in `#[cfg(test)] mod tests` of `src/window_chrome/mod.rs`:

```rust
#[test]
fn inset_is_zero_in_full_screen() {
    assert_eq!(inset(true, true, 1.0, 84.0), 0.0);
    assert_eq!(inset(false, false, 1.0, 84.0), 0.0);
    assert_eq!(inset(true, false, 1.0, 90.0), 90.0);
}
#[test]
fn inset_ignores_egui_zoom() {
    assert_eq!(inset(true, false, 2.0, 84.0), 42.0);
}
#[test]
fn buttons_are_centred_in_the_header() {
    assert_eq!(button_origin(0, 16.0, 38.0, 14.0, 20.0), (16.0, 12.0));
    assert_eq!(button_origin(2, 16.0, 38.0, 14.0, 23.0), (62.0, 12.0));
}
#[test]
fn spacing_follows_appkit() {
    assert_eq!(spacing(Some(9.0), Some(32.0)), 23.0);
    assert_eq!(spacing(Some(7.0), Some(27.0)), 20.0);
    assert_eq!(spacing(None, Some(27.0)), 20.0);
    assert_eq!(spacing(Some(27.0), Some(27.0)), 20.0);
}
#[test]
fn bar_height_lands_on_whole_points() {
    assert_eq!(snap_bar_height(38.0, 1.0), 38.0);
    assert_eq!(snap_bar_height(37.0, 1.0), 38.0); // room 11.5 → 12
    assert_eq!(snap_bar_height(38.0, 2.0) * 2.0, 76.0);
}
#[test]
fn double_click_setting_parses() {
    assert_eq!(parse_double_click(Some("Maximize"), false), DoubleClick::Zoom);
    assert_eq!(parse_double_click(Some("Fill"), false), DoubleClick::Fill);
    assert_eq!(parse_double_click(Some("Minimize"), false), DoubleClick::Minimize);
    assert_eq!(parse_double_click(Some("Future"), false), DoubleClick::Nothing);
    assert_eq!(parse_double_click(None, true), DoubleClick::Minimize);
    assert_eq!(parse_double_click(None, false), DoubleClick::Zoom);
}
#[test]
fn viewport_flags_only_on_macos() {
    let v = apply_viewport(egui::ViewportBuilder::default());
    let expected = if cfg!(target_os = "macos") { Some(false) } else { None };
    assert_eq!(v.titlebar_shown, expected);
    assert_eq!(v.title_shown, expected);
    assert_eq!(v.fullsize_content_view, expected.map(|b| !b));
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test --lib window_chrome::`
Expected: compile error (module/functions do not exist).

- [ ] **Step 3: Implement the module** with the signatures above. Register it in `src/lib.rs` as `pub mod window_chrome;`. In `build_native_options()` set `options.viewport = window_chrome::apply_viewport(options.viewport);` after the icon. Do not add `pub mod appkit;` yet (Task 2 adds it; no empty stubs).

- [ ] **Step 4: Run the tests**

Run: `cargo test --lib window_chrome::`
Expected: 7 passed.

- [ ] **Step 5: Gates and commit**

```bash
rustfmt --edition 2024 src/window_chrome/mod.rs src/lib.rs
cargo clippy --all-targets -- -D warnings
git add src/window_chrome/mod.rs src/lib.rs
git commit -m "feat(window-chrome): geometri header dan opsi viewport title bar macOS"
```

(If the repo's edition differs, use the `edition` from `Cargo.toml`.)

---

### Task 2: AppKit layer (align buttons, drag, double-click)

**Files:**
- Create: `src/window_chrome/appkit.rs`
- Modify: `src/window_chrome/mod.rs` (`#[cfg(target_os = "macos")] mod appkit;` + the public wrappers)
- Modify: `Cargo.toml` macOS dependency block (~line 197)

**Interfaces:**
- Consumes: `button_origin`, `spacing`, `record_measured_width`, `DoubleClick`, `parse_double_click` from Task 1.
- Produces (in `crate::window_chrome`, compiled on every platform, no-ops off macOS):
  - `pub fn align_traffic_lights(frame: &eframe::Frame, ctx: &egui::Context, header_height: f32)`: only when `ctx.viewport_id() == egui::ViewportId::ROOT` and not full screen. Stores the window number in `ctx.data_mut` under `egui::Id::new("tabular-window-chrome").with(ctx.viewport_id())`, then calls `appkit::align(frame, (header_height * ctx.zoom_factor()) as f64, 16.0)`.
  - `pub fn drag_area(ui: &mut egui::Ui, rect: egui::Rect)`: no-op off macOS and in full screen. Interacts `rect` with `Sense::click_and_drag()` (id `"tabular-titlebar-drag"`, no focus). On `primary_pressed && (is_pointer_button_down_on() || clicked())` it calls `appkit::record_presses()` (installs once) and `title_bar_press(ctx, primary_down)`. When that returns `true`, it sends `egui::ViewportCommand::StartDrag`.
- In `appkit.rs` (`#![allow(unsafe_code)]` only if the crate denies it; check `lib.rs` lints first):
  - `pub(super) fn align(frame: &eframe::Frame, height: f64, left: f64)`: port of fastframe `appkit::align`. Path: `frame.window_handle()` → `RawWindowHandle::AppKit` → `NSView` → `window()` → `standardWindowButton(CloseButton)` → `superview()` (parent) → `superview()` (container). Set the container frame height to `height` with `origin.y = window.frame().size.height - height`. Set the parent to `origin.y = 0, height = height`. Move each button to `button_origin(...)`, writing only when the value changed. Call `record_measured_width(x + width)` for the zoom button.
  - `pub(super) fn window_number(frame: &eframe::Frame) -> Option<isize>`
  - `pub(super) fn double_click_defaults() -> (Option<String>, bool)`: `NSUserDefaults::standardUserDefaults()` keys `AppleActionOnDoubleClick` and `AppleMiniaturizeOnDoubleClick`
  - `pub(super) fn record_presses()`: one `NSEvent::addLocalMonitorForEventsMatchingMask_handler(LeftMouseDown, ...)`, guarded by a `thread_local! Cell<bool>`. It keeps the latest mouse-down per window number in a `thread_local! RefCell<MouseDowns>`, prunes closed windows, returns the event unchanged, and `mem::forget`s the monitor.
  - `struct MouseDowns(HashMap<isize, Option<Retained<NSEvent>>>)` with `record(&NSEvent)` and `take(window) -> Kept { Press(Retained<NSEvent>), Taken, Unknown }`
  - `pub(super) fn title_bar_press(window: Option<isize>, down: bool) -> bool`: port of fastframe `title_bar_press`:
    - `Kept::Taken` → `false`
    - `Kept::Unknown` → `down`
    - `clickCount != 2` with a kept press → `performWindowDragWithEvent(&event)` while `down`, then `false`
    - `clickCount == 2` → `performSelector_withObject_afterDelay(sel!(performZoom:) | sel!(performMiniaturize:), None, 0.0)` per `parse_double_click(double_click_defaults())`, nothing for `Fill`/`Nothing`, then `false`
- Cargo (macOS block only), the feature sets fastframe v0.19.0 uses:
  - `objc2-app-kit = { version = "0.3", default-features = false, features = ["std", "block2", "NSApplication", "NSButton", "NSControl", "NSEvent", "NSResponder", "NSView", "NSWindow"] }`
  - `raw-window-handle = "0.6"`
  - add `"NSDate"`, `"NSGeometry"`, `"NSObjCRuntime"`, `"NSRunLoop"` (`performSelector:withObject:afterDelay:`) and `"NSUserDefaults"` to the existing `objc2-foundation` features
  - Add a one-line Indonesian comment saying both crates are already pulled in by eframe/winit. If a compile error names a missing feature, add exactly that one.
- `unsafe`: Tabular does not forbid `unsafe_code` (`src/platform_macos.rs` already uses it), so no lint attribute is needed.

- [ ] **Step 1: Write the failing tests** in `appkit.rs` `#[cfg(test)]` (macOS only, port of fastframe's):

```rust
fn mouse_down(window: isize, clicks: isize, time: f64) -> Retained<NSEvent> { /* NSEvent::mouseEventWithType_..._pressure(LeftMouseDown, NSPoint::new(100.,10.), empty, time, window, None, 1, clicks, 0.).expect("mouse event") */ }

#[test]
fn a_window_takes_only_its_own_press_once() {
    let mut downs = MouseDowns::default();
    downs.record(&mouse_down(7, 2, 1.));
    downs.record(&mouse_down(8, 1, 2.));
    downs.record(&mouse_down(7, 1, 3.));
    assert!(matches!(downs.take(7), Kept::Press(e) if e.clickCount() == 1));
    assert!(matches!(downs.take(7), Kept::Taken));
    assert!(matches!(downs.take(9), Kept::Unknown));
    assert!(matches!(downs.take(8), Kept::Press(e) if e.clickCount() == 1));
}

#[test]
fn a_kept_press_is_used_once() {
    MOUSE_DOWNS.with_borrow_mut(|d| d.record(&mouse_down(0, 2, 1.)));
    assert!(!title_bar_press(Some(0), true));
    assert!(!title_bar_press(Some(0), true));
    assert!(title_bar_press(Some(1), true));
    assert!(!title_bar_press(Some(1), false));
}
```

And in `mod.rs` tests (all platforms):

```rust
#[test]
fn drag_area_without_input_sends_no_viewport_command() {
    let ctx = egui::Context::default();
    let output = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| drag_area(ui, ui.max_rect()));
    });
    let root = output.viewport_output.get(&egui::ViewportId::ROOT);
    assert!(root.is_none_or(|v| v.commands.is_empty()));
}
```

(If egui 0.36 renamed `Context::run` or `CentralPanel::show(ctx, …)`, use its equivalent headless pass. The assertion stays the same.)

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test --lib window_chrome::`
Expected: compile error (`MouseDowns`, `title_bar_press`, `drag_area` missing).

- [ ] **Step 3: Implement `appkit.rs` and the wrappers** per the Interfaces above. Every `unsafe` block gets a `// SAFETY:` comment in Indonesian (eframe gives a live `NSView`; runs on the main thread). Put the MIT attribution in the module doc comment of `mod.rs`.

- [ ] **Step 4: Run tests and clippy for all targets**

Run: `cargo test --lib window_chrome:: && cargo clippy --all-targets -- -D warnings && cargo check --target aarch64-apple-ios`
Expected: all pass. If the iOS target is not installed, skip the last command and confirm by reading that nothing outside `#[cfg(target_os = "macos")]` names an AppKit type.

- [ ] **Step 5: Commit**

```bash
rustfmt --edition 2024 src/window_chrome/mod.rs src/window_chrome/appkit.rs
git add Cargo.toml Cargo.lock src/window_chrome/
git commit -m "feat(window-chrome): lapisan AppKit untuk tombol jendela, drag, dan double-click"
```

---

### Task 3: Menu bar becomes the macOS header

**Files:**
- Modify: `src/window_egui/app_impl.rs:4401` (`_frame` → `frame`)
- Modify: `src/window_egui/app_menu.rs:310-394`
- Modify: `AGENTS.md` (Layout table, new row after "Menu bar")

**Interfaces:**
- Consumes: `window_chrome::{integrated_title_bar, header_height, traffic_light_inset, align_traffic_lights, drag_area}`.
- Produces: `pub(crate) fn header_shows_menus(auto_hide: bool, revealed: bool) -> bool` (`!auto_hide || revealed`) in `app_menu.rs`.

- [ ] **Step 1: Write the failing test** in `app_menu.rs` `#[cfg(test)]`:

```rust
#[test]
fn header_shows_menus_cases() {
    assert!(header_shows_menus(false, false));
    assert!(header_shows_menus(true, true));
    assert!(!header_shows_menus(true, false));
}
```

- [ ] **Step 2: Run it to see it fail**

Run: `cargo test --lib header_shows_menus_cases`
Expected: FAIL, function not defined.

- [ ] **Step 3: Implement**
  - In `App::ui` (`app_impl.rs:4401`), rename `_frame` to `frame` and, right before `self.render_app_menu_bar(root_ui);`, call `crate::window_chrome::align_traffic_lights(frame, ctx, crate::window_chrome::header_height(ctx));`. If `frame` is not in scope at that point (the body may be split into helpers), pass it down or make the call at the top of `ui()`, since it only needs `ctx`.
  - In `render_app_menu_bar`: when `window_chrome::integrated_title_bar()` is true, take a new branch and leave the current two branches untouched for other platforms:
    - Keep the auto-hide reveal logic (Alt/F10 toggle, Esc, closing when the pointer leaves). Change the trigger zone to `p.y <= header_height` and the menu zone to `p.y <= header_height + 4.0`.
    - Always show `egui::Panel::top("app_menu_bar").exact_size(header_height(ctx)).resizable(false)`.
    - Inside the panel: first call `window_chrome::drag_area(ui, ui.max_rect())`, then `ui.add_space(traffic_light_inset(ctx))`. Then call `render_menu_bar_content`, which shows the menus only when `header_shows_menus(self.auto_hide_menu_bar, self.menu_bar_revealed)` and always shows the right-hand Pin/Auto-hide button. Pass the boolean in as a new `show_menus: bool` parameter; on the existing non-macOS call sites it is `true`.
    - Centre the menu row vertically in the 38-point panel (`ui.with_layout(Layout::left_to_right(Align::Center), ...)` or vertical padding). The menus should line up with the middle of the traffic lights.
  - Change the toast text for auto-hide on macOS only: `"Menu items are now set to auto-hide. Hover over the title bar to reveal them."` (English, ASCII only).
  - Add an AGENTS.md Layout row: `| macOS title bar | src/window_chrome/ (geometry + AppKit), menu bar in src/window_egui/app_menu.rs | Full-size content view, traffic lights centred in the 38 pt menu row each frame (root viewport only), header drags the window; ported from fastframe-titlebar (MIT) |`.

- [ ] **Step 4: Run the test and the UI-string/glyph guards**

Run: `cargo test --lib header_shows_menus_cases && cargo test --test ui_english_strings --test ui_glyph_coverage && cargo clippy --all-targets -- -D warnings`
Expected: all pass.

- [ ] **Step 5: Format and run the whole suite**

Run: `rustfmt --edition 2024 src/window_egui/app_menu.rs src/window_egui/app_impl.rs && cargo fmt --all --check && cargo test`
Expected: pass. `perf_big_document` may fail in the full suite because of load; rerun it on its own before treating it as a regression.

- [ ] **Step 6: Manual check on macOS** (`cargo run`; native buttons are not in egui's own screenshot, so check by eye or with `screencapture -l$(osascript -e 'tell app "System Events" to id of window 1 of process "tabular"') /tmp/header.png`):
  - No grey system title bar. The three buttons sit inside the menu row and are vertically centred. "File" starts to the right of the green button.
  - Dragging empty header space moves the window, including on a Force Touch trackpad. Double-clicking empty space zooms (or follows System Settings).
  - Clicking File/Edit/... opens the menu without moving the window. The Pin/Auto-hide button works.
  - With auto-hide on, the header stays as an empty strip with the buttons. Hovering at the top or pressing Alt/F10 shows the menus inside it.
  - Enter full screen (green button): the menus start at the left edge and nothing overlaps. Leave full screen: the buttons are centred again.
  - Resize the window and change the egui zoom (Cmd +/-): the buttons stay centred and do not overlap "File".
  - Light and dark themes both look right. Windows/Linux behaviour is unchanged (code review: the non-macOS branches are untouched).

- [ ] **Step 7: Commit**

```bash
git add src/window_egui/app_menu.rs src/window_egui/app_impl.rs AGENTS.md
git commit -m "feat(ui): menu bar jadi header terintegrasi dengan traffic lights di macOS"
```
