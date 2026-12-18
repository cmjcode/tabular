# Wave 7A: Dev Toolbox (JWT, Base64/URL, Hash, UUID, Timestamp, Regex, JSON↔YAML, Cron)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One "Dev Toolbox" tab with nine small offline tools that backend developers otherwise open a website for: JWT decode/verify, Base64 and URL encode/decode, hashes and HMAC, UUID generate/inspect, timestamp convert, regex tester, JSON↔YAML, cron explain + next runs. Everything is local; nothing leaves the machine.

**Architecture:** A headless module `src/dev_tools/` (pure functions, one file per tool, no `egui`, no `window_egui`) plus one tab renderer `src/window_egui/dev_toolbox_ui.rs`. The tab is a "special tab" like Project Home (`QueryTab::dev_toolbox_state`). Tool output is recomputed only when the input changes (cached per tool), on the UI thread: every tool is CPU-only and bounded by an input cap, so no background job is needed. Session restore remembers only which tool was open, never the inputs (they hold tokens and secrets).

**Tech Stack:** Rust 2024, egui 0.36, crates already in the tree: `base64` 0.23, `sha2` 0.11, `sha1` 0.11, `md-5` 0.11 (`md_5`), `hmac` 0.13, `regex` 1, `chrono` 0.4, `percent-encoding` 2.3, `serde_json`. New direct dependencies: `uuid` (already in `Cargo.lock` 1.28 via `bson`/`mssql-client`) and `serde_norway` (see D2).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §4 row 6: "**Kotak alat dev** (JWT decode, Base64, hash, UUID, timestamp, regex tester, JSON↔YAML, cron) | Murah, dipakai tiap hari, semua lokal | S". Recommendation: build 1, 6, 2, 3 first; this plan is first in order because it is the cheapest.

## Decisions

- **D1 Cron: own parser, no crate.** Five fields (minute hour day-of-month month day-of-week) plus `@yearly @annually @monthly @weekly @daily @midnight @hourly`. Next runs are found by stepping minute by minute from `after + 1 min`, bounded to 4 years (≈2.1 M iterations worst case, Feb 29), which is fast enough and easy to verify. Day-of-month and day-of-week follow Vixie cron: when both are restricted (neither is `*`), a day matches if **either** matches. Quartz 6/7-field syntax is rejected with a clear error, not half-parsed.
- **D2 YAML: add `serde_norway` 0.9** (fork of the deprecated `serde_yaml`, `MIT OR Apache-2.0`, pure Rust via `unsafe-libyaml-norway`). Reason: `src/repo_setup/yaml.rs` is a deliberately small subset parser whose `Yaml` enum has only `Str` scalars, so `"123"` and `123` would both become the same value and the conversion would silently change types. Fallback if the owner rejects the dependency: JSON→YAML with a hand-written emitter and YAML→JSON via `repo_setup::yaml::parse` with YAML 1.2 core-schema scalar inference, documenting that quoted numbers become numbers. Open decision for the owner (see report).
- **D3 UUID: add `uuid = { version = "1.28", features = ["v4", "v7"] }`** (`Apache-2.0 OR MIT`; same crate and major already in `Cargo.lock`, only the features are new).
- **D4 JWT: decode + HMAC verify only.** HS256/HS384/HS512 verify with `hmac` + `sha2`. RS*/ES*/PS* show "Signature not checked: needs the public key (not supported yet)". No `jsonwebtoken` crate: it pulls `ring`/`aws-lc` and we only need base64url + HMAC.
- **D5 Licenses:** CI runs `cargo deny check advisories bans sources` (`.github/workflows/rust.yml:131-139`); `deny.toml` has no `[licenses]` section, so licenses are not gated. Still record the licenses above in the commit message. Both new crates come from crates.io (`allow-registry` default) and neither links a second SQLite.

## Global Constraints

- Branch `roadmap/wave-7a-dev-toolbox` from `main`, worktree `.worktrees/wave-0`. Never `git stash`. Keep edits local to the lines a task names; other waves edit `app_impl.rs`, `editor.rs`, `session_restore.rs` in parallel.
- Comments and doc comments in Bahasa Indonesia; UI strings in English (`tests/ui_english_strings.rs`).
- Icons only from `egui_icons::icons::ICON_*` (verified to exist: `ICON_HANDYMAN`, `ICON_TOKEN`, `ICON_SWAP_HORIZ`, `ICON_FINGERPRINT`, `ICON_TAG`, `ICON_SCHEDULE`, `ICON_REGULAR_EXPRESSION`, `ICON_DATA_OBJECT`, `ICON_CALENDAR_CLOCK`, `ICON_CONTENT_COPY`, `ICON_LINK`). No emoji, no `✓ ✕ ×`.
- New UI uses `style::tokens` (`SPACE_*`, `TEXT_*`, `RADIUS_*`), `style::Tone` / `style::tone_color`, and kit widgets `style::section_header`, `style::empty_state`, `style::pill`, `style::ai_icon_button`.
- `src/dev_tools/` must not import `eframe`, `egui` or `window_egui` (it is headless and also compiled for iOS).
- Errors: one `thiserror` enum `dev_tools::ToolError { #[error("{0}")] Invalid(String), #[error("{0}")] Unsupported(String), #[error("Input is larger than {0} KB")] TooLarge(usize) }`. No `unwrap()` on user input.
- Input cap: `pub const MAX_INPUT_BYTES: usize = 1_048_576;` in `dev_tools/mod.rs`; each tool returns `ToolError::TooLarge(1024)` above it.
- Special-tab checklist (every new tab kind in this wave): add the field next to `project_home_state` everywhere `project_home_state` appears: `src/models/structs.rs:2026` (field) and `:3321` (default), `src/editor.rs:99`, `:336`, `:482`, `:893`, `src/session_restore.rs:139` (`is_plain_query_tab`), `:305` (`tab_kind`), `:846` (`restore_tab`), the round-trip test at `:1233`, and the render dispatch chain in `src/window_egui/app_impl.rs:~3385`. Run `grep -n project_home_state src -r` before and after; the new field must appear the same number of times.
- Gates per task: `cargo clippy --all-targets -- -D warnings`; `rustfmt --edition 2024 <changed files>` (never `cargo fmt -- file`); `cargo test --lib dev_tools::` plus the task's tests; UI tasks also `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`.
- Disk is nearly full: if `target/debug/incremental` exceeds ~10 GB and no cargo process runs, delete it before building.

## Review Focus

1. **A pasted JWT, HMAC key or password never reaches disk.** Session restore stores only `{ tool }`; `session.json` after using the JWT tool contains no part of the token. Test `toolbox_session_kind_has_no_inputs` (Task 8).
2. **Cron with both day-of-month and day-of-week restricted** (`0 9 1 * MON`) fires on the 1st **and** on every Monday (Vixie OR rule), and `0 9 * * 7` equals Sunday. Test `cron_dom_dow_or_rule_and_sunday_7` (Task 6).
3. **Cron across a DST change** in the local zone: a nonexistent local minute (spring forward) is skipped, an ambiguous one (fall back) fires once. `next_runs` is generic over `chrono::TimeZone` and maps every naive minute through `resolve_local`; the test `next_runs_skip_nonexistent_local_times` pins that helper (no `chrono-tz` dependency needed) (Task 6).
4. **Base64 with whitespace, missing padding or URL-safe alphabet** decodes instead of erroring; binary output that is not UTF-8 is shown as hex, not as replacement characters. Test `base64_decode_is_lenient_and_binary_shows_hex` (Task 2).
5. **Timestamps in seconds vs milliseconds vs microseconds vs nanoseconds** are told apart by magnitude, and negative / pre-1970 values work. Test `timestamp_units_by_magnitude` (Task 4).

---

### Task 1: Module skeleton and JWT decode/verify

**Files:**
- Create: `src/dev_tools/mod.rs`, `src/dev_tools/jwt.rs`
- Modify: `src/lib.rs` (add `pub mod dev_tools;` in alphabetical position, near `pub mod deeplink;`)

**Interfaces:**
- Produces in `mod.rs`: `ToolError`, `MAX_INPUT_BYTES`, `pub(crate) fn check_size(input: &str) -> Result<(), ToolError>`, and `pub mod {jwt, codec, hash, ids, time, regex_test, yaml_json, cron};` (declare each module in the task that creates it).
- Produces in `jwt.rs`:
  ```rust
  pub struct JwtParts {
      pub header: serde_json::Value,
      pub payload: serde_json::Value,
      pub alg: String,              // "HS256", "RS256", "none", ... ("" bila tidak ada)
      pub claims: Vec<ClaimNote>,   // exp, iat, nbf dalam urutan itu, bila ada
  }
  pub struct ClaimNote { pub name: &'static str, pub unix: i64, pub utc: String, pub status: ClaimStatus }
  pub enum ClaimStatus { Ok, Expired, NotYetValid, Info }
  pub enum Verify { Valid, Invalid, NotChecked(String) }
  pub fn decode(token: &str, now_unix: i64) -> Result<JwtParts, ToolError>;
  pub fn verify(token: &str, secret: &[u8]) -> Verify;
  ```
- `decode` trims whitespace and a leading `Bearer ` (case-insensitive). Segments are base64url without padding (`base64::engine::general_purpose::URL_SAFE_NO_PAD`; accept padded input by trimming `=`). Two segments (unsigned JWS) are accepted; five segments (JWE) → `Unsupported("Encrypted tokens (JWE) cannot be decoded without the key")`.
- `exp` < now → `Expired`; `nbf` > now → `NotYetValid`; `iat` → `Info`. `utc` is RFC 3339.

- [ ] **Step 1: Write failing tests** in `jwt.rs`:
  - `decodes_hs256_sample`: the token `eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c` decodes with `alg == "HS256"`, `payload["name"] == "John Doe"`, one claim `iat` with `unix == 1516239022`.
  - `verify_hs256_with_secret`: `verify(token, b"your-256-bit-secret") == Verify::Valid`; with `b"wrong"` → `Invalid`.
  - `expired_and_not_yet_valid`: build tokens with `exp = now - 1` and `nbf = now + 60`; statuses are `Expired` and `NotYetValid`.
  - `bearer_prefix_and_bad_input`: `"Bearer <token>"` decodes; `"abc"` → `Err(Invalid(_))`; five segments → `Err(Unsupported(_))`.
  - `rs256_is_not_checked`: header `{"alg":"RS256"}` → `verify` returns `NotChecked(_)`.
- [ ] **Step 2:** `cargo test --lib dev_tools::jwt` → FAIL (module missing).
- [ ] **Step 3:** Implement. HMAC via `hmac::Hmac<sha2::Sha256|Sha384|Sha512>` and `verify_slice` (constant-time).
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dev-tools): headless JWT decode and HMAC verification`.

### Task 2: Base64, URL and hex codecs

**Files:**
- Create: `src/dev_tools/codec.rs`

**Interfaces:**
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum B64Variant { Standard, UrlSafe }
pub fn base64_encode(data: &[u8], variant: B64Variant, pad: bool) -> String;
pub fn base64_decode(input: &str) -> Result<Vec<u8>, ToolError>; // abaikan whitespace, padding opsional, deteksi alfabet URL-safe dari '-' / '_'
pub fn url_encode(input: &str, component: bool) -> String;      // component=true: encodeURIComponent; false: hanya karakter yang tidak sah di URL
pub fn url_decode(input: &str, plus_as_space: bool) -> Result<String, ToolError>;
pub enum Decoded { Text(String), Binary { hex: String, len: usize } }
pub fn show_bytes(bytes: Vec<u8>) -> Decoded;                    // UTF-8 valid → Text, selain itu hex dengan spasi tiap 2 byte, maks 64 KB tampil
```

- [ ] **Step 1: Write failing tests:**
  - `base64_round_trip_both_alphabets`: `"hello?>"` round-trips in both variants; `UrlSafe` output contains no `+` or `/`.
  - `base64_decode_is_lenient_and_binary_shows_hex`: `"aGVs\nbG8"` → `b"hello"`; `"_-8"` decodes as URL-safe; bytes `[0xff, 0x00]` → `Decoded::Binary { hex: "ff 00", len: 2 }`.
  - `url_component_vs_full`: `url_encode("a b&c/d", true) == "a%20b%26c%2Fd"`; `url_encode("a b&c/d", false) == "a%20b&c/d"`; `url_decode("a+b%20c", true) == "a b c"`; `url_decode("%zz", false)` → `Err(Invalid(_))`.
- [ ] **Step 2:** `cargo test --lib dev_tools::codec` → FAIL.
- [ ] **Step 3:** Implement with `base64` 0.23 engines and `percent_encoding` (`NON_ALPHANUMERIC` minus `-_.~` for component mode; a custom `AsciiSet` of controls + space + `"<>\`{}|\\^` for full mode).
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dev-tools): base64, URL and hex codecs`.

### Task 3: Hashes, HMAC and UUIDs

**Files:**
- Create: `src/dev_tools/hash.rs`, `src/dev_tools/ids.rs`
- Modify: `Cargo.toml` (`uuid = { version = "1.28", features = ["v4", "v7"] }` after `bson`, with comment `# Dev Toolbox: UUID v4/v7 (crate sudah ada di tree lewat bson).`)

**Interfaces:**
```rust
// hash.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlg { Md5, Sha1, Sha256, Sha384, Sha512 }
impl HashAlg { pub const ALL: [HashAlg; 5]; pub fn label(self) -> &'static str; }
pub fn digest_hex(alg: HashAlg, data: &[u8]) -> String;
pub fn hmac_hex(alg: HashAlg, key: &[u8], data: &[u8]) -> String;
// ids.rs
pub fn uuid_v4() -> String;
pub fn uuid_v7() -> String;
pub struct UuidInfo { pub canonical: String, pub version: Option<usize>, pub variant: String, pub unix_ms: Option<i64> }
pub fn inspect_uuid(input: &str) -> Result<UuidInfo, ToolError>; // terima tanpa tanda hubung, huruf besar, kurung kurawal, prefix urn:uuid:
```

- [ ] **Step 1: Write failing tests:**
  - `known_digests`: `digest_hex(Sha256, b"abc") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"`; `Md5` of `b""` == `"d41d8cd98f00b204e9800998ecf8427e"`; `Sha1` of `b"abc"` == `"a9993e364706816aba3e25717850c26c9cd0d89d"`.
  - `hmac_rfc4231_case2`: `hmac_hex(Sha256, b"Jefe", b"what do ya want for nothing?") == "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"`.
  - `uuid_versions_and_v7_time`: `inspect_uuid(&uuid_v4())?.version == Some(4)`; for v7, `unix_ms` is within 5 s of `chrono::Utc::now()`; `inspect_uuid("{6BA7B810-9DAD-11D1-80B4-00C04FD430C8}")` → version 1, canonical lowercase hyphenated.
- [ ] **Step 2:** `cargo test --lib dev_tools::hash dev_tools::ids` → FAIL.
- [ ] **Step 3:** Implement (`md_5::Md5`, `sha1::Sha1`, `sha2::*`, `hmac::Hmac<_>`, `uuid::Uuid::{new_v4, now_v7, parse_str}`; v7 time from `get_timestamp()`).
- [ ] **Step 4:** → PASS. `cargo tree -i uuid` shows one `uuid` version.
- [ ] **Step 5:** Commit `feat(dev-tools): hashes, HMAC and UUID v4/v7 (uuid: Apache-2.0 OR MIT)`.

### Task 4: Timestamp converter

**Files:**
- Create: `src/dev_tools/time.rs`

**Interfaces:**
```rust
pub enum TsUnit { Seconds, Millis, Micros, Nanos }
pub struct TimeView {
    pub unit: Option<TsUnit>,  // None bila input berupa teks tanggal
    pub unix_s: i64, pub unix_ms: i64,
    pub utc_rfc3339: String, pub local: String, // local: "%Y-%m-%d %H:%M:%S %:z"
    pub relative: String,      // "3 hours ago" / "in 2 days" terhadap `now`
}
pub fn parse_time(input: &str, now: chrono::DateTime<chrono::Utc>) -> Result<TimeView, ToolError>;
pub fn relative(from: i64, now: i64) -> String;
```
- Numeric input: unit by absolute digit count: ≤ 11 seconds, 12-14 ms, 15-17 µs, ≥ 18 ns (so year 1970-5138 in seconds; negative numbers allowed). Text input: RFC 3339, `YYYY-MM-DD HH:MM:SS` (local), `YYYY-MM-DD` (local midnight), RFC 2822.

- [ ] **Step 1: Write failing tests:**
  - `timestamp_units_by_magnitude`: `1700000000` → Seconds, `1700000000000` → Millis, `1700000000000000` → Micros, `1700000000000000000` → Nanos; all give `utc_rfc3339 == "2023-11-14T22:13:20+00:00"`. `-86400` → `"1969-12-31T00:00:00+00:00"`.
  - `parses_text_dates`: `"2023-11-14T22:13:20Z"` → `unix_s == 1700000000`; `"Tue, 14 Nov 2023 22:13:20 +0000"` same; `"yesterday"` → `Err(Invalid(_))`.
  - `relative_wording`: `relative(0, 3600) == "1 hour ago"`, `relative(7200, 0) == "in 2 hours"`, `relative(5, 5) == "now"`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement with `chrono`. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dev-tools): timestamp converter`.

### Task 5: Regex tester and JSON↔YAML

**Files:**
- Create: `src/dev_tools/regex_test.rs`, `src/dev_tools/yaml_json.rs`
- Modify: `Cargo.toml` (`serde_norway = "0.9"`, comment `# Dev Toolbox: JSON<->YAML (fork serde_yaml yang dipelihara; MIT OR Apache-2.0).`) — only if D2 is accepted; otherwise implement the fallback named in D2 and keep the same signatures.

**Interfaces:**
```rust
// regex_test.rs
#[derive(Clone, Copy, Default)]
pub struct RegexFlags { pub case_insensitive: bool, pub multi_line: bool, pub dot_all: bool, pub ignore_whitespace: bool }
pub struct RegexMatch { pub range: std::ops::Range<usize>, pub groups: Vec<(Option<String>, Option<std::ops::Range<usize>>)> }
pub struct RegexReport { pub matches: Vec<RegexMatch>, pub truncated: bool }
pub const MAX_MATCHES: usize = 1000;
pub fn run_regex(pattern: &str, flags: RegexFlags, text: &str) -> Result<RegexReport, ToolError>;
pub fn replace_all(pattern: &str, flags: RegexFlags, text: &str, replacement: &str) -> Result<String, ToolError>;
// yaml_json.rs
pub fn json_to_yaml(input: &str) -> Result<String, ToolError>;
pub fn yaml_to_json(input: &str, pretty: bool) -> Result<String, ToolError>;
```
- `run_regex` builds with `regex::RegexBuilder` and `.size_limit(1 << 20)`; the error text is the `regex` error's `to_string()` (it already points at the column). Ranges are byte offsets into `text`.

- [ ] **Step 1: Write failing tests:**
  - `regex_groups_and_flags`: `(?P<y>\d{4})-(\d{2})` on `"2024-05 and 1999-12"` → 2 matches; first match group 0 name `Some("y")` range `0..4`. `case_insensitive` makes `abc` match `"ABC"`. Invalid pattern `"("` → `Err(Invalid(msg))` with `msg` non-empty.
  - `regex_truncates_at_limit`: pattern `.` over 2000 chars → `matches.len() == 1000`, `truncated`.
  - `json_yaml_round_trip_keeps_types`: `{"a":1,"b":"1","c":true,"d":null,"e":[1.5]}` → YAML → JSON equals the original as `serde_json::Value`.
  - `yaml_errors_are_reported`: `"a: [1, 2"` → `Err(Invalid(_))`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dev-tools): regex tester and JSON/YAML conversion`.

### Task 6: Cron explain and next runs

**Files:**
- Create: `src/dev_tools/cron.rs`

**Interfaces:**
```rust
pub struct CronSpec { /* bitset per field: minute u64, hour u32, dom u32, month u16, dow u8; dom_star, dow_star: bool */ }
pub fn parse_cron(expr: &str) -> Result<CronSpec, ToolError>;
pub fn describe(spec: &CronSpec) -> String;
pub fn next_runs<Tz: chrono::TimeZone>(spec: &CronSpec, after: &chrono::DateTime<Tz>, n: usize) -> Vec<chrono::DateTime<Tz>>;
pub(crate) fn resolve_local<T: Clone>(r: chrono::LocalResult<T>) -> Option<T>; // None → lewati; Ambiguous → yang pertama
```
- Syntax: `*`, `a`, `a-b`, `*/n`, `a-b/n`, lists `a,b`, month names `JAN-DEC`, day names `SUN-SAT`, `7` = Sunday. Six or seven fields → `Invalid("Tabular reads 5-field cron (minute hour day month weekday); seconds and years are not supported")`.
- `describe` examples (exact copy, asserted): `*/15 * * * *` → `"Every 15 minutes"`; `0 9 * * 1-5` → `"At 09:00, Monday through Friday"`; `0 0 1 * *` → `"At 00:00, on day 1 of the month"`; anything else → `"At minute {m}, hour {h}, day {dom}, month {mon}, weekday {dow}"` with the raw fields.

- [ ] **Step 1: Write failing tests:**
  - `cron_parses_and_describes`: the three exact descriptions above; `@daily` equals `0 0 * * *`.
  - `cron_dom_dow_or_rule_and_sunday_7`: from `2024-01-31T00:00Z` (`FixedOffset::east_opt(0)`), `0 9 1 * MON` next 3 runs = Feb 1 09:00 (Thu, day 1), Feb 5 09:00 (Mon), Feb 12 09:00 (Mon). `0 9 * * 7` and `0 9 * * 0` give identical runs.
  - `next_runs_leap_day`: `0 0 29 2 *` after `2025-03-01` → first run `2028-02-29T00:00`.
  - `next_runs_skip_nonexistent_local_times`: `resolve_local(LocalResult::None) == None`, `resolve_local(LocalResult::Ambiguous(a, b)) == Some(a)`.
  - `cron_rejects_bad_input`: `"60 * * * *"`, `"* * * *"`, `"0 0 * * * *"` → `Err(Invalid(_))`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement per D1 (step in naive local minutes, map with `tz.from_local_datetime(..)` + `resolve_local`, stop after 4 × 366 × 1440 steps). **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(dev-tools): cron parser, description and next runs`.

### Task 7: Dev Toolbox tab (UI)

**Files:**
- Create: `src/window_egui/dev_toolbox_ui.rs`
- Modify: `src/window_egui/mod.rs` (`pub mod dev_toolbox_ui;` next to `pub mod project_home_ui;` at :72)
- Modify: special-tab checklist sites (Global Constraints) with `dev_toolbox_state: Option<crate::window_egui::dev_toolbox_ui::DevToolboxTabState>`
- Modify: `src/window_egui/app_impl.rs:~3388` (render dispatch: `dev_toolbox_ui::render_active_tab(self, ui)`)

**Interfaces:**
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Tool { #[default] Jwt, Base64, Url, Hash, Uuid, Timestamp, Regex, JsonYaml, Cron }
impl Tool { pub const ALL: [Tool; 9]; pub fn label(self) -> &'static str; pub fn icon(self) -> &'static str; pub fn key(self) -> &'static str; pub fn from_key(k: &str) -> Option<Tool>; }
#[derive(Default)] pub struct DevToolboxTabState { pub tool: Tool, /* input/output buffers + cache key per tool, all transient */ }
pub fn open(t: &mut Tabular, tool: Option<Tool>);           // satu tab toolbox; buka ulang = aktifkan + ganti tool bila Some
pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui);
```
- Labels (exact): "JWT", "Base64", "URL Encode", "Hash", "UUID", "Timestamp", "Regex", "JSON / YAML", "Cron" (no `↔` in labels). Icons: `ICON_TOKEN`, `ICON_DATA_OBJECT`, `ICON_LINK`, `ICON_FINGERPRINT`, `ICON_TAG`, `ICON_CALENDAR_CLOCK`, `ICON_REGULAR_EXPRESSION`, `ICON_SWAP_HORIZ`, `ICON_SCHEDULE`.
- Layout: left rail (tool list, `selectable_label`) and right pane: `style::section_header(ui, tool.icon(), tool.label(), Some(hint))`, input `TextEdit::multiline` with monospace `.family(egui::FontFamily::Monospace)` (not `.monospace()`, see memory note), output read-only with a copy button (`style::ai_icon_button(ui, ICON_CONTENT_COPY.codepoint, "Copy")`). Errors use `style::tone_color(ctx, Tone::Danger)`. Empty input shows `style::empty_state`.
- Recompute only when `(tool, input, options)` hash changes; store the result in the tab state. Regex highlights matches in the sample text with a `LayoutJob` (background colour `Tone::Info` at 40 alpha).
- Tab title: `format!("{} Dev Toolbox", ICON_HANDYMAN.codepoint)`.

- [ ] **Step 1: Write failing tests** (in `dev_toolbox_ui.rs`):
  - `tool_keys_round_trip`: `Tool::from_key(t.key()) == Some(t)` for all; keys are lowercase ASCII.
  - `opening_twice_reuses_the_tab`: on an isolated `Tabular::new()` (pattern `project_home_ui.rs:600 isolated()`), `open(t, None)` twice → one tab with `dev_toolbox_state`; `open(t, Some(Tool::Cron))` switches tool on the same tab.
  - `tool_icons_are_icon_font`: every `Tool::icon()` char is in `U+E000..=U+F8FF` or `U+F0000..=U+FFFFD`.
- [ ] **Step 2:** `cargo test --lib dev_toolbox_ui` → FAIL.
- [ ] **Step 3:** Implement, and walk the special-tab checklist (grep count check).
- [ ] **Step 4:** → PASS, plus `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`. Visual check per `egui-visual-check-screenshot` memory: one screenshot per tool with sample input; no box glyphs.
- [ ] **Step 5:** Commit `feat(ui): Dev Toolbox tab`.

### Task 8: Menu, palette, session restore, docs

**Files:**
- Modify: `src/window_egui/app_menu.rs` (Tools menu: `Item("Dev Toolbox", "Tools: Dev Toolbox", None)` after `"Decrypt Exported File…"`; `PALETTE_COMMANDS` entries `("Tools: Dev Toolbox", "JWT, Base64, hash, UUID, timestamp, regex, JSON/YAML and cron tools, all offline")` and one per tool `("Tools: Decode JWT", ...)`, `("Tools: Explain Cron Expression", ...)`; handlers in `run_extra_command` next to `"Project: Home"` at :821)
- Modify: `src/session_restore.rs` (`SessionTabKind::DevToolbox { tool: String }`, written in `tab_kind`, reopened in `restore_tab` via `dev_toolbox_ui::open(t, Tool::from_key(&tool))`)
- Modify: `docs/USER_GUIDE.md` (section "Dev Toolbox"), `docs/WHATS_NEW.md` (entry under the next version heading), `AGENTS.md` Layout table (row "Dev Toolbox | `src/dev_tools/` (headless), `src/window_egui/dev_toolbox_ui.rs` | Offline JWT/Base64/URL/hash/UUID/timestamp/regex/JSON-YAML/cron; inputs never saved to the session")

**Interfaces:**
- Consumes: `dev_toolbox_ui::open`, `Tool::{key, from_key}` (Task 7).

- [ ] **Step 1: Write failing tests:**
  - In `app_menu.rs` tests: `dev_toolbox_command_is_handled`: `run_extra_command(&mut t, "Tools: Dev Toolbox")` is true, `command_keys()` contains it, and one tab with `dev_toolbox_state` exists. Existing `new_palette_commands_are_handled_by_the_extra_executor` must still pass.
  - In `session_restore.rs` tests: extend `every_special_tab_kind_roundtrips` with `DevToolbox { tool: "cron" }`; new `toolbox_session_kind_has_no_inputs`: put the JWT sample from Task 1 in the tab input, build the snapshot (`snapshot(&t, None)`), serialize, assert the JSON does not contain `"eyJ"` and does contain `"type":"dev_toolbox"` and `"tool":"jwt"` (`SessionTabKind` is `#[serde(tag = "type", rename_all = "snake_case")]`, `src/session_restore.rs:44`).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement and write the docs. **Step 4:** → PASS; then the full gates: `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features collab -- -D warnings`, `cargo fmt --all --check`, `cargo test`.
- [ ] **Step 5:** Commit `feat(dev-tools): menu, palette and session restore for the Dev Toolbox`. Mark roadmap §4 row 6 with `*Selesai (Wave 7A).*`.

## Left for later

- RS/ES/PS JWT verification with a pasted PEM/JWK (needs `rsa`/`p256` crates; decide when asked).
- Diff tool, number base converter, colour picker, Lorem ipsum: not in the spec row; add as `Tool` variants later without changing the architecture.
- Opening the toolbox prefilled from context (e.g. "Decode JWT" on a response header value in the HTTP tab): a follow-up once the tab exists (`open` already takes the tool).
