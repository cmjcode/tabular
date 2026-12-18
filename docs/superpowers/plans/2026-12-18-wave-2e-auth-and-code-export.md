# Wave 2E: OAuth 2.0 Authorization Code + PKCE, Token Refresh, JWT RS/ES, Code Export for Every Auth Type

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:**
- OAuth 2.0 gets the authorization code grant with PKCE through a loopback callback in the system browser.
- Access tokens refresh automatically, before expiry and once on a 401.
- JWT Bearer signs with RS256/384/512 and ES256/384 keys.
- "Copy as Code" produces working code for every auth type and for file bodies, instead of "not yet supported" notes.

**Architecture:**
- JWT signing moves to a `jwt_sign` dispatcher in `src/http_auth/sign.rs`. HS* keeps HMAC; RS*/ES* use `ring` (already in `Cargo.lock` through rustls), with PEM parsed by hand (base64 is a direct dependency).
- OAuth code flow pieces live in a new headless `src/http_auth/oauth2_code.rs`: PKCE, authorize URL, callback parsing, token exchange and refresh. The loopback listener follows the sign-in pattern in `src/sync/auth.rs:95-200`.
- Refresh happens inside `http_auth::execute`. New tokens travel back on `HttpClientResponse.oauth_update`, and the UI writes them to the tab or to the folder/collection the auth was inherited from.
- Code export gains a per-auth strategy:
  - native client support where a language has it (curl `--digest`/`--ntlm`/`--aws-sigv4`, Python `requests`, PHP `CURLAUTH_*`);
  - otherwise headers signed at export time (OAuth 1.0, AWS SigV4), or an `ACCESS_TOKEN` environment variable (OAuth 2.0 without a stored token).

**Tech Stack:** Rust 2024, `ring` 0.17 (direct dependency, already in the tree), `reqwest`, `sha2`, `base64`, `rand`, eframe/egui 0.36.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.2 item 3 ("OAuth 2.0 authorization code + PKCE dengan callback loopback, refresh otomatis; JWT RS256/ES256") and item 9 ("Code export untuk semua jenis auth"). Gap rows in §2.2: "OAuth 2.0 authorization code + PKCE, refresh token; JWT RS/ES" (`src/http_auth/oauth2.rs`) and "Code export menolak Digest/OAuth/AWS/NTLM/binary" (`src/http_code_export.rs:87-188`).

**Depends on:** Wave 2A Task 1 (`HttpClientResponse: Default`) and Task 3 (`http_auth::execute` takes `&ClientSettings`). Wave 2D Task 2/3 (the OpenAPI importer maps `authorizationCode`; this plan switches it to the new grant).

## Findings this plan is based on (verified 2026-12-18 on `wave-0` @ `7520c97`)

- `JwtAlgorithm` (`src/http_auth/mod.rs:24-41`) is HS256/384/512 only. `sign::jwt_hs(alg, secret, secret_base64, payload)` (`src/http_auth/sign.rs:82-118`) builds the header `{"alg","typ"}`. `static_headers` calls it (`mod.rs:229-241`), and an empty secret sends `bearer_token` unchanged.
- `OAuth2Grant` (`mod.rs:64-85`) has Manual, ClientCredentials and Password.
  - `oauth2::access_token` (`oauth2.rs:99-147`) posts `token_form` (:40) and caches the token in process memory, keyed by a SHA-256 of the config (:12-31).
  - `parse_token_response` (:67) reads only `access_token`/`expires_in`, so refresh tokens are dropped.
- `HttpAuthExtra` (`mod.rs:86-136`) is `#[serde(default)]`, with `Default` derived:
  - `secret_fields_mut()` returns `[(&str, &mut String); 9]` (:140-152);
  - `SECRET_FIELD_NAMES: [&str; 9]` (:155-165);
  - `map_text` (:168-197).

  Three places get secret handling for free from `secret_fields_mut`:
  - keychain storage (`http_client.rs:30-35`, `:79-87`);
  - session redaction (`session_restore.rs:186-210`);
  - deletion (`secrets::delete_http_secrets`).
- `http_auth::execute` (`mod.rs:269-331`):
  - the OAuth2 branch (:275-284) fetches a token only when `oauth2_access_token` is empty;
  - Digest goes through `digest::execute(client, spec)` (`digest.rs:153`), NTLM through `ntlm::execute` (`ntlm.rs:309`, builder from 2A Task 3);
  - `insert_header` (:334).
- The auth editor is `render_auth_editor(ui, &mut ParentAuth, allow_inherit, inherit_hint)` (`src/http_client.rs:2697`). The same editor serves the request tab (`render_auth_panel` :2646-2667, through a `ParentAuth` draft) and the folder/collection "Edit Auth…" dialog (`src/window_egui/render_dialogs.rs:2621`). The JWT fields are at :2805-2840 and the OAuth2 fields at :2898-2930.
- Postman import of OAuth 2.0: `parse_postman_auth_extra` (`http_collection.rs:2092`), `grant_type` mapping at :2170. Authorization code falls back to Manual today.
- Inherited auth: `http_send::state_parent_auth` (`http_send.rs:86`) finds the source `(name, &ParentAuth)`. `http_collection::set_parent_auth(workspaces, ws_id, folder_id, Option<ParentAuth>) -> bool` (`http_collection.rs:430`) writes it back but does not save. `save_workspaces` (:525) saves.
- Code export:
  - `build_export` (`http_code_export.rs:87-216`) sets `unsupported_auth_note` for Digest, OAuth 1.0, AWS and NTLM, and for OAuth 2.0 without a token (:116-145);
  - file parts and the binary body are rendered for cURL only, with a trailing note (:22-34);
  - renderers `to_curl` :288, `to_python` :343, `to_javascript` :407, `to_nodejs` :475, `to_go` :547, `to_php` :653, `to_rust` :733;
  - tests start at :815, including `unsupported_auth_kind_emits_note_across_all_langs` (:1043).
- Signers usable at export time: `sign::oauth1_header(auth, method, &Url, form, &OAuth1Nonce)` (`sign.rs:139`) and `sign::aws_sigv4(auth, method, &Url, Option<&[u8]>, now)` (:216).
- Loopback precedent:
  - `sync/auth.rs:112` binds `127.0.0.1:0`, opens the browser with `url_opener::open_url`, and answers the browser with a small HTML page;
  - iOS gating rule from `AGENTS.md`: anything that needs processes or sockets for a desktop browser flow is `#[cfg(not(target_os = "ios"))]`.

## Global Constraints

- Branch `roadmap/wave-2e-auth` from `main` after 2A and 2D are merged; worktree `.worktrees/wave-0`. Merge into local `main` when done. Never `git stash`.
- Comments in Bahasa Indonesia; UI strings in English (the browser callback page too). Icons from `egui_icons::icons::ICON_*` (`ICON_LOGIN`, `ICON_KEY`, `ICON_VPN_KEY`, `ICON_SYNC`, `ICON_CANCEL`, `ICON_UPLOAD_FILE` exist). Spacing and colours from `style::tokens` / `style::Tone`.
- New user-facing actions: a `MENUS` entry plus `PALETTE_COMMANDS` and `NEW_COMMANDS` (`app_menu.rs:936`); tab-scoped commands use `split_view::focused_tab_index(t)`.
- `oauth2_code.rs` and `sign.rs` are headless. The browser flow runs on a background thread, never on the UI thread. `crate::runtime::block_on` is allowed there because it is not a `window_egui` file.
- Tokens:
  - Refresh tokens and private keys are secrets. The refresh token is added to `secret_fields_mut`/`SECRET_FIELD_NAMES`; the JWT key already lives in `jwt_secret`.
  - Tokens are never logged; log lines name the token URL only, like `oauth2.rs:145`.
  - Tokens are never sent to the AI (`http_auth::redacted_summary`, :345, must not print them).
- The callback listener binds only to loopback (`127.0.0.1`, `[::1]`, `localhost`). It accepts one valid callback, checks `state`, and stops after success, cancel or 180 s.
- Exported code may contain credentials, as today. Signed headers in exported code carry a comment that they expire.
- Gates per task: both clippy runs, `rustfmt --edition 2024 <files>`, `cargo test --lib http_auth` / `http_code_export`; full `cargo test` at the end. UI tasks: `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`.

## New dependency

| Crate | Why | In `Cargo.lock` today |
|---|---|---|
| `ring = "0.17"` (direct) | RSA PKCS#1 v1.5 SHA-256/384/512 and ECDSA P-256/P-384 fixed-length signatures for JWT RS*/ES* | yes, 0.17.14 (through `rustls-webpki`/`hickory-proto`) |

`p256`/`rsa` were considered. `p256` is not in the tree. `rsa` 0.10 is in the tree only through `sqlx-mysql` and would need a second key parser. `ring` covers both algorithms with one API.

## Review Focus

1. **The OAuth callback rejects a mismatched `state`** (CSRF) and an `error=` redirect with the provider's description. The flow then ends with an error, and the listener is closed. Tests: `callback_state_mismatch_is_rejected`, `callback_error_shows_description` (Task 3), `cancel_stops_listener` (Task 4).
2. **An expired access token with a refresh token is refreshed before sending.** A refresh that fails sends nothing and says "Sign in again". A rotated refresh token replaces the old one, including when the auth is inherited from a folder. Tests: `expired_token_refreshes_before_send`, `failed_refresh_does_not_send`, `rotated_refresh_token_is_returned` (Task 5), `inherited_auth_update_writes_parent` (Task 6).
3. **The refresh token is a secret everywhere:** in the keychain, redacted in sessions, deleted with the connection, and stripped by the Postman export. Tests: `refresh_token_is_a_secret_field` (Task 2), and 2D's `export_strips_every_secret_field` passes unchanged because it iterates `SECRET_FIELD_NAMES`.
4. **JWT keys in the wrong format fail with an actionable message.**
   - A SEC1 EC key → "Convert the key to PKCS#8: `openssl pkcs8 -topk8 -nocrypt -in key.pem`".
   - An encrypted key → "Encrypted private keys are not supported".
   - A P-256 key with ES384 → a mismatch message.

   Nothing panics. Test: `jwt_key_errors_are_actionable` (Task 1).
5. **No language in "Copy as Code" prints "not yet supported" for any auth type**, and file bodies appear in every language except browser JavaScript, which keeps a note. Test: `every_auth_type_exports_in_every_language` (Task 7), `file_bodies_export_everywhere_but_browser_js` (Task 8).

---

### Task 1: JWT RS*/ES* signing

**Files:**
- Modify: `Cargo.toml` (`ring = "0.17"`), `src/http_auth/mod.rs` (`JwtAlgorithm` :24-41, `HttpAuthExtra` gets `jwt_kid: String`, `map_text`, `static_headers` :229-241), `src/http_auth/sign.rs` (:82), `src/http_client.rs` (JWT editor :2805-2840)
- Create: `src/http_auth/testdata/jwt_test_rsa.pem`, a 2048-bit test-only key. Generate it once with `openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048`. Add a header comment line "TEST KEY - never use" above the PEM block; the PEM parser skips text outside the markers.
- Test: `src/http_auth/sign.rs`

**Interfaces:**
- Produces:
  ```rust
  pub enum JwtAlgorithm { HS256, HS384, HS512, RS256, RS384, RS512, ES256, ES384 }   // ALL: [_; 8]
  impl JwtAlgorithm { pub fn is_asymmetric(self) -> bool; }
  /// Tanda tangani payload JSON. HS*: `key` = secret (opsional Base64). RS*/ES*: `key` = PEM private key.
  pub fn jwt_sign(alg: JwtAlgorithm, key: &str, key_base64: bool, payload: &str, kid: &str) -> Result<String, String>;
  pub(crate) fn pem_blocks(pem: &str) -> Result<(String /*label*/, Vec<u8> /*der*/), String>;
  ```
- Key handling:
  - `PRIVATE KEY` (PKCS#8) → `RsaKeyPair::from_pkcs8` or `EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING | ECDSA_P384_SHA384_FIXED_SIGNING, der, &SystemRandom)`.
  - `RSA PRIVATE KEY` (PKCS#1) → `RsaKeyPair::from_der`.
  - `EC PRIVATE KEY` → the SEC1 conversion error.
  - `ENCRYPTED PRIVATE KEY` → the encrypted-key error.
- The JWT header is `{"alg", "typ": "JWT"}`, plus `"kid"` when the kid is not empty.
- `jwt_hs` becomes a private helper of `jwt_sign`. `static_headers` calls `jwt_sign`, and the empty-key rule (send `bearer_token` as-is) stays.
- UI:
  - For an asymmetric algorithm, the secret field is relabelled "Private key (PEM)". It becomes a multiline masked field with a "Load from File…" button (`ICON_UPLOAD_FILE`; `rfd` plus a read of at most 64 KB on click), and the Base64 check box is hidden.
  - A "Key ID (kid)" field is shown for all algorithms.

- [ ] **Step 1: Write failing tests:**
  - `es256_signature_verifies`: generate a key with `EcdsaKeyPair::generate_pkcs8`, wrap it as PEM, sign, then verify with `ring::signature::UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, kp.public_key())` over `header.payload`. The signature is 64 bytes after base64url decoding.
  - `rs256_signature_verifies`: use the fixture key, and verify with `RSA_PKCS1_2048_8192_SHA256` against `kp.public()`.
  - `kid_is_in_header`.
  - `jwt_key_errors_are_actionable`: SEC1, encrypted, garbage, and a P-256 key with ES384.
  - `hs256_matches_jwt_io_example` (:329) still passes through `jwt_sign`.
- [ ] **Step 2:** `cargo test --lib http_auth::sign` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo tree -i ring` shows one version.
- [ ] **Step 5:** Commit `feat(http-auth): JWT RS256/384/512 and ES256/384`.

### Task 2: OAuth 2.0 model for the authorization code grant

**Files:**
- Modify:
  - `src/http_auth/mod.rs`: `OAuth2Grant` :64-85, `HttpAuthExtra` :86-136, `secret_fields_mut` :140, `SECRET_FIELD_NAMES` :155, `map_text` :168;
  - `src/http_auth/oauth2.rs`: `token_form` :40 refuses the new grant ("Use Get New Access Token");
  - `src/http_collection.rs`: Postman mapping :2160-2177;
  - `src/http_import/openapi.rs`: the Wave 2D `authorizationCode`/`accessCode` mapping.
- Test: `src/http_auth/mod.rs`, `src/http_collection.rs`, `src/http_import/openapi.rs`

**Interfaces:**
- Produces:
  ```rust
  pub enum OAuth2Grant { Manual, ClientCredentials, Password, AuthorizationCode }   // ALL: [_; 4]; label "Authorization Code (PKCE)"
  // HttpAuthExtra baru:
  pub oauth2_auth_url: String,
  pub oauth2_callback_url: String,      // kosong = DEFAULT_CALLBACK_URL
  pub oauth2_disable_pkce: bool,        // false = PKCE S256 aktif (default struct = false)
  pub oauth2_refresh_token: String,     // rahasia
  pub oauth2_expires_at: i64,           // unix detik; 0 = tidak diketahui
  pub const DEFAULT_CALLBACK_URL: &str = "http://127.0.0.1:8765/callback";
  // secret_fields_mut -> [_; 10] (+ "oauth2_refresh_token"); SECRET_FIELD_NAMES -> [_; 10]
  ```
- `map_text` covers `oauth2_auth_url` and `oauth2_callback_url`.
- Postman: `authorization_code` and `authorization_code_with_pkce` → `AuthorizationCode`, with `authUrl` → `oauth2_auth_url`, `redirect_uri` → `oauth2_callback_url`, and `refreshToken` → `oauth2_refresh_token`.
- The OpenAPI importer maps `authorizationCode`/`accessCode` to `AuthorizationCode`, with `authorizationUrl` and `tokenUrl`. It drops the Wave 2D warning.

- [ ] **Step 1: Write failing tests:**
  - `refresh_token_is_a_secret_field`: `secret_fields_mut().len() == 10`, and one entry is named `oauth2_refresh_token`.
  - `old_auth_json_still_parses` (extends `mod.rs:539`): the new fields default, and PKCE is on.
  - `postman_authorization_code_imports`.
  - `openapi_authorization_code_maps_to_grant`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `session_restore` tests pass, and `redact_http_state` clears the new secret.
- [ ] **Step 5:** Commit `feat(http-auth): authorization code grant fields`.

### Task 3: PKCE, authorize URL and callback parsing (headless)

**Files:**
- Create: `src/http_auth/oauth2_code.rs` (register in `src/http_auth/mod.rs`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct Pkce { pub verifier: String, pub challenge: String }
  pub fn pkce_from_verifier(verifier: &str) -> Pkce;          // challenge = base64url(sha256(verifier)), tanpa padding
  pub fn new_pkce() -> Pkce;                                  // 32 byte acak → 43 karakter
  pub fn new_state() -> String;                               // 16 byte acak, hex
  pub fn callback_url(a: &HttpAuthExtra) -> &str;             // kosong → DEFAULT_CALLBACK_URL
  /// Validasi URL callback: http, host loopback, path. Mengembalikan (host, port, path).
  pub fn loopback_target(url: &str) -> Result<(String, u16, String), String>;
  pub fn authorize_url(a: &HttpAuthExtra, redirect_uri: &str, state: &str, pkce: Option<&Pkce>) -> Result<String, String>;
  /// Baris request "GET /callback?code=..&state=.. HTTP/1.1" → code.
  pub fn parse_callback(request_line: &str, expected_path: &str, expected_state: &str) -> Result<String, String>;
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct TokenSet { pub access_token: String, pub refresh_token: Option<String>, pub expires_at: Option<i64> }
  pub fn parse_token_set(body: &str, now: i64) -> Result<TokenSet, String>;
  pub fn code_token_form(a: &HttpAuthExtra, code: &str, redirect_uri: &str, verifier: Option<&str>) -> Vec<(String, String)>;
  pub fn refresh_token_form(a: &HttpAuthExtra) -> Result<Vec<(String, String)>, String>;
  ```
- `authorize_url` keeps any existing query on `oauth2_auth_url` and appends `response_type=code`, `client_id`, `redirect_uri`, `scope` (when set), `state`, and `code_challenge` + `code_challenge_method=S256` when PKCE is on. Values are percent-encoded with `percent-encoding`, which is in the tree.
- `parse_token_set` keeps the error wording of `oauth2::parse_token_response` (`oauth2.rs:67`). `expires_at = now + expires_in`.
- The client credential placement follows `oauth2_client_auth_in_body`, as in `token_form`.
- `refresh_token_form` errors with "No refresh token; sign in again" when the token is empty.

- [ ] **Step 1: Write failing tests:**
  - `pkce_matches_rfc7636_vector`: verifier `dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk` → challenge `E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM`.
  - `authorize_url_has_all_params_and_keeps_query`.
  - `pkce_can_be_disabled`.
  - `loopback_only`: `http://127.0.0.1:8765/cb` OK, `http://localhost:0/cb` OK (port 0 means pick one), `https://example.com/cb` → error, `http://10.0.0.5/cb` → error.
  - `callback_state_mismatch_is_rejected`.
  - `callback_error_shows_description`: `error=access_denied&error_description=User+denied` → `Err` contains "User denied".
  - `callback_wrong_path_is_ignored_error`.
  - `token_set_reads_refresh_and_expiry`.
- [ ] **Step 2:** `cargo test --lib http_auth::oauth2_code` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-auth): PKCE and authorization code helpers`.

### Task 4: Loopback sign-in flow

**Files:**
- Modify: `src/http_auth/oauth2_code.rs`
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[cfg(not(target_os = "ios"))]
  pub fn run_code_flow(
      a: &HttpAuthExtra,
      settings: &crate::http_client_config::ClientSettings,
      cancel: &std::sync::atomic::AtomicBool,
      open_browser: &dyn Fn(&str) -> Result<(), String>,
      timeout: std::time::Duration,                 // UI: 180 dtk
  ) -> Result<TokenSet, String>;
  ```
- Steps, all blocking on the calling background thread:
  1. `loopback_target`, then `TcpListener::bind((host, port))` with `set_nonblocking(true)`. Port 0 uses the bound port in `redirect_uri`.
  2. `new_state`, plus `new_pkce` unless disabled.
  3. `open_browser(authorize_url)`. An error is returned as "Could not open the browser: …", with the URL included so the user can copy it.
  4. Poll `accept` every 100 ms until cancel (→ "Sign-in cancelled") or timeout (→ "Sign-in timed out after 180 s").
  5. On a connection, read the request line and run `parse_callback`. Reply with an HTML page: "Signed in. You can close this tab and return to Tabular." or "Sign-in failed: <message>". A request to another path (favicon) gets a 404, and the loop keeps waiting.
  6. Exchange the code: `POST token_url` with `code_token_form` through `settings.builder_for(token_url)` inside `crate::runtime::block_on` → `parse_token_set`.
- The listener is dropped on every exit path.

- [ ] **Step 1: Write failing tests** with a fake token server (a `TcpListener` that answers `{"access_token":"A","refresh_token":"R","expires_in":3600}` and captures the form). The `open_browser` closure plays the browser: it parses the authorize URL and does a `std::net::TcpStream` GET to `redirect_uri?code=C&state=<state from URL>`.
  - `code_flow_exchanges_code_with_verifier`: the token form contains `grant_type=authorization_code`, `code=C`, `code_verifier=<43 chars>`, and `redirect_uri` with the bound port; the result is `A`/`R`/`expires_at`.
  - `cancel_stops_listener`: set cancel from the closure without calling back → `Err("Sign-in cancelled")`, and the port can be bound again.
  - `timeout_reports`: 300 ms timeout.
  - `browser_open_failure_includes_url`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-auth): loopback authorization code flow`.

### Task 5: Automatic refresh in `execute`

**Files:**
- Modify: `src/http_auth/mod.rs` (`execute` :269-331), `src/http_auth/oauth2_code.rs`, `src/models/structs.rs` (`HttpClientResponse.oauth_update: Option<OAuthUpdate>`), `src/http_send.rs` (`send_with` copies it)
- Test: `src/http_auth/mod.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct OAuthUpdate { pub access_token: String, pub refresh_token: String, pub expires_at: i64 }
  pub async fn refresh(client: &reqwest::Client, a: &HttpAuthExtra, now: i64) -> Result<TokenSet, String>;
  pub fn needs_refresh(a: &HttpAuthExtra, now: i64) -> bool;   // ada refresh token + token URL + expires_at>0 + now+30 >= expires_at
  pub struct Executed { pub response: reqwest::Response, pub oauth_update: Option<OAuthUpdate> }
  pub async fn execute(client, spec, settings) -> Result<Executed, String>;   // tadinya Result<Response, String>
  ```
- Behaviour for `HttpAuthType::OAuth2` with any grant:
  - If `needs_refresh`, refresh first. On failure, return `Err("Refreshing the OAuth 2.0 token failed: <msg>. Sign in again.")` without sending.
  - The request is sent with the (new) token. If the response is 401, a refresh token exists, and no refresh happened yet in this call, refresh once and rebuild and resend with `build_request`. The spec is rebuilt, so file bodies are reopened.
  - `oauth_update` is `Some` whenever a refresh succeeded. When the provider sends no new refresh token, the old one is kept.
- Callers of `execute` (`http_send::send_with` and the tests) adapt.

- [ ] **Step 1: Write failing tests**, with a fake server holding both the token endpoint and the API on one listener that loops over connections, recording paths and `Authorization` headers:
  - `expired_token_refreshes_before_send`: `expires_at = now - 10` → the first hit is `POST /token` with `grant_type=refresh_token`, the second is the API with `Bearer NEW`, and `oauth_update.access_token == "NEW"`.
  - `failed_refresh_does_not_send`: the token endpoint returns 400 → `Err` contains "Sign in again", and the API is never hit.
  - `unauthorized_triggers_one_refresh_and_retry`: the API answers 401 then 200 → exactly one refresh, two API hits, final status 200.
  - `rotated_refresh_token_is_returned`.
  - `valid_token_sends_without_refresh`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test --lib -- http_auth http_send` → PASS.
- [ ] **Step 5:** Commit `feat(http-auth): refresh OAuth 2.0 tokens automatically`.

### Task 6: Sign-in UI and token write-back

**Files:**
- Modify:
  - `src/http_client.rs`: `render_auth_editor` :2697 returns an action; OAuth2 fields :2898-2930; `render_auth_panel` :2646; `apply_response` :3608;
  - `src/window_egui/render_dialogs.rs`: :2621, the folder/collection Edit Auth dialog;
  - `src/models/structs.rs`: `HttpClientState` transient `oauth_flow: Option<OAuthFlowJob>` and `pending_oauth_update: Option<OAuthUpdate>`;
  - `src/window_egui/app_impl.rs`: `render_http_tab` :1562-1650 drains the update;
  - `src/window_egui/app_menu.rs`.
- Create: `src/window_egui/http_oauth_jobs.rs`
- Test: `src/window_egui/http_oauth_jobs.rs`, `app_menu` tests

**Interfaces:**
- Produces:
  ```rust
  pub(crate) enum AuthEditorAction { GetToken, CancelSignIn, ClearTokens }
  pub(crate) struct OAuthFlowStatus<'a> { pub running: bool, pub last_error: Option<&'a str> }
  pub(crate) fn render_auth_editor(ui, state: &mut ParentAuth, allow_inherit: bool, inherit_hint: Option<&str>,
                                   flow: Option<OAuthFlowStatus<'_>>) -> Option<AuthEditorAction>;
  // http_oauth_jobs.rs
  pub(crate) struct OAuthFlowJob { pub rx: std::sync::mpsc::Receiver<Result<TokenSet, String>>, pub cancel: Arc<AtomicBool>, pub last_error: Option<String> }
  pub(crate) fn start(auth: HttpAuthExtra, settings: Arc<ClientSettings>) -> OAuthFlowJob;   // thread + run_code_flow(…, url_opener::open_url, 180 dtk)
  /// Tulis token ke tab (auth sendiri) atau ke folder/collection sumber auth warisan, lalu simpan.
  pub(crate) fn apply_update(t: &mut Tabular, tab_idx: usize, update: OAuthUpdate);
  pub(crate) fn update_target(state: &HttpClientState, workspaces: &[HttpWorkspace]) -> UpdateTarget;
  pub(crate) enum UpdateTarget { Tab, Parent { ws_id: String, folder_id: Option<String> }, Nowhere }
  ```
- `update_target`: when the request's own `auth_type` is `OAuth2`, the target is `Tab`. When it is `InheritParent` and `http_send::state_auth_scope` plus `resolve_parent_auth_source` resolve to an OAuth2 parent, the target is `Parent`. Otherwise `Nowhere`.
- `apply_update` for `Parent`: `set_parent_auth`, then `save_workspaces` in `spawn_then`. An `Err` gives `toasts.error("Could not save the new token: …")`. Saved HTTP connection tabs also persist through the existing `save_http_state` path.
- Editor, Authorization Code grant fields:
  - "Auth URL", "Token URL", "Client ID", "Client Secret (optional with PKCE)", "Scope";
  - "Callback URL", with the hint "Register this exact redirect URI with the provider";
  - the check box "Use PKCE (S256)".
- Editor buttons and status:
  - "Get New Access Token" (`ICON_LOGIN`). While running, it reads "Waiting for the browser…", with a "Cancel" button (`ICON_CANCEL`).
  - Token status: "Token expires in 42 min", "Token expired", or "No token", plus "Refresh Now" (when a refresh token exists) and "Clear Tokens".
  - Errors show in `Tone::Danger`.
- The Edit Auth dialog (folder/collection) gets the same button. Its job lives on `Tabular::folder_oauth_flow: Option<(ws_id, folder_id, OAuthFlowJob)>`.
- Menu: Tools → "Get OAuth 2.0 Token" with key `"HTTP: Get OAuth 2.0 Token"`. It runs on the focused HTTP tab when its effective auth is OAuth2 with the authorization code grant; otherwise it shows the toast "This request does not use OAuth 2.0 authorization code".
- iOS: the button is hidden and the hint reads "Sign-in with a browser callback is not available on iPad; paste an access token instead."

- [ ] **Step 1: Write failing tests:**
  - `update_target_tab_parent_nowhere`, using the `live_collection` fixture shape from `http_send.rs:440`.
  - `inherited_auth_update_writes_parent`: `apply_update` on an inheriting tab sets the folder's `ParentAuth.auth.oauth2_access_token`. Check `t.yaak_workspaces` in memory; the disk save goes through the job.
  - `get_token_command_requires_code_grant`, with the key in `NEW_COMMANDS`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. UI gates are green. Manual check against a real provider: a GitHub OAuth app with callback `http://127.0.0.1:8765/callback`, or a local Keycloak. Sign in, send, set `oauth2_expires_at` in the past, send again, and see the refresh.
- [ ] **Step 5:** Commit `feat(http-auth): browser sign-in for OAuth 2.0 and token write-back`.

### Task 7: Code export for every auth type

**Files:**
- Modify: `src/http_code_export.rs` (`ReqExport` :45-56, `build_export` :87-216, every renderer, tests from :815)
- Test: same file

**Interfaces:**
- Produces, inside `http_code_export.rs`:
  ```rust
  enum AuthExport {
      None,
      Headers,                                     // sudah dimasukkan ke ReqExport.headers
      Basic(String, String),
      /// Handshake yang hanya bisa dilakukan library: Digest atau NTLM (+ domain).
      Handshake { kind: HandshakeKind, user: String, pass: String, domain: String },
      /// Header sudah ditandatangani saat ekspor (OAuth 1.0, AWS); comment menyebut kedaluwarsa.
      Signed { note: &'static str },
      /// Token OAuth 2.0 belum ada: baca ACCESS_TOKEN dari environment; comment berisi perintah curl untuk token.
      TokenFromEnv { token_curl: String },
      AwsCurl { region: String, service: String, key: String, secret: String, session: String },
  }
  enum HandshakeKind { Digest, Ntlm }
  ```
- Per-language support matrix:

  | Auth | cURL | Python (`requests`) | PHP (cURL ext) | JS fetch / Node axios / Go / Rust |
  |---|---|---|---|---|
  | Digest | `--digest -u u:p` | `HTTPDigestAuth(u, p)` | `CURLOPT_HTTPAUTH => CURLAUTH_DIGEST` + `CURLOPT_USERPWD` | request without auth + comment naming the library (`digest-fetch`, `github.com/icholy/digest`, `diqwest`) |
  | NTLM | `--ntlm -u 'DOMAIN\u:p'` | `from requests_ntlm import HttpNtlmAuth` | `CURLAUTH_NTLM` | same comment pattern (`httpntlm`, `github.com/Azure/go-ntlmssp`, none for Rust → "use curl") |
  | AWS SigV4 | `--aws-sigv4 "aws:amz:<region>:<service>" --user AK:SK` (+ `x-amz-security-token` header) | signed headers | signed headers | signed headers |
  | OAuth 1.0 | signed `Authorization` header | same | same | same |
  | OAuth 2.0 without token | `ACCESS_TOKEN=$(curl … \| jq -r .access_token)` then the request | `os.environ["ACCESS_TOKEN"]` | `getenv('ACCESS_TOKEN')` | `process.env` / `os.Getenv` / `std::env::var` |

- Signed headers:
  - They come from `sign::aws_sigv4(&auth, method, &url, body, Utc::now())` and `sign::oauth1_header(&auth, method, &url, form, &OAuth1Nonce::fresh())`.
  - Each carries the comment "Signed at <UTC time>; the signature expires (AWS: 15 minutes) — export again for a fresh one".
  - AWS with a streamed body (file upload) signs `UNSIGNED-PAYLOAD`, as `mod.rs:304-310` does.
- The token command for OAuth 2.0 without a token:
  - client credentials and password grants → a curl `POST` built from `oauth2::token_form`;
  - authorization code → the comment "Get a token with Tabular (Auth > Get New Access Token) and export ACCESS_TOKEN".
- `unsupported_auth_note` and `auth_comment` (:237) are removed.

- [ ] **Step 1: Write failing tests:**
  - `every_auth_type_exports_in_every_language`: for each `HttpAuthType` except NoAuth/InheritParent and each `CodeLang::all()`, the output does not contain "not yet supported", and it is not empty.
  - `curl_digest_and_ntlm_flags`.
  - `python_digest_uses_requests_auth`.
  - `php_ntlm_sets_curlauth`.
  - `aws_curl_uses_aws_sigv4_flag`.
  - `aws_python_has_signed_headers_and_expiry_comment`: contains `x-amz-date` and `Authorization: AWS4-HMAC-SHA256`.
  - `oauth2_without_token_reads_env_everywhere`.
  - Replace `unsupported_auth_kind_emits_note_across_all_langs` (:1043) with the matrix test.
- [ ] **Step 2:** `cargo test --lib http_code_export` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): Copy as Code for every auth type`.

### Task 8: Code export for file bodies; docs

**Files:**
- Modify: `src/http_code_export.rs` (`generate` :10-35 trailing note; renderers), `docs/HTTP_API_REPOSITORY.md` (sections "OAuth 2.0 sign-in", "JWT keys", "Copy as Code"), `docs/WHATS_NEW.md`, roadmap §3.2 items 3 and 9 (mark done)
- Test: `src/http_code_export.rs`

**Interfaces:**
- Binary body and multipart file parts per language:
  - Python: `files={"doc": open(path, "rb")}` / `data=open(path, "rb")`;
  - Node: `fs.createReadStream` with `FormData` from `form-data`, or a `fs.readFileSync` body;
  - Go: `os.Open` plus `mime/multipart.Writer`;
  - PHP: `new CURLFile(path)` / `file_get_contents`;
  - Rust: `reqwest::blocking::multipart::Form::new().file(name, path)?` / `std::fs::read(path)?`.
- Browser JavaScript (`CodeLang::JavaScript`) cannot read local paths. It keeps a note: "Pick the file with <input type=file>; browsers cannot read local paths".
- The generic trailing note in `generate` is removed.

- [ ] **Step 1: Write failing tests:** `file_bodies_export_everywhere_but_browser_js`, and update `file_uploads_export_to_curl_and_note_elsewhere` (:901).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement and write the docs. In the docs, state the limits:
  - SEC1 EC keys must be converted;
  - encrypted keys are not supported;
  - browser sign-in is not on iOS;
  - Digest/NTLM in JS/Go/Rust need the named library.
- [ ] **Step 4:** → PASS. Full gates: both clippy runs, `cargo fmt --all --check`, `cargo test`.
- [ ] **Step 5:** Commit `feat(http): Copy as Code for file uploads in every language`. Merge into local `main`.

## Out of scope (and why)

- **OAuth 2.0 device code and implicit grants, and OpenID Connect discovery.** Not asked for in §3.2. Implicit is deprecated by OAuth 2.1. Device code can follow the same `TokenSet` path later.
- **Private-key JWT client authentication (`client_assertion`) at the token endpoint.** This combines Tasks 1 and 3 and is a small follow-up when someone needs it.
- **Exported code that performs Digest/NTLM handshakes by hand in JS/Go/Rust.** The named libraries do it correctly; generating that code would be a maintenance burden.
