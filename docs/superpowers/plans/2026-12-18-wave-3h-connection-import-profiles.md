# Wave 3H: Import from DataGrip and TablePlus; Reusable SSH and Credential Profiles

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:**
- Import connections from DataGrip (`dataSources.xml`) and TablePlus (`Connections.plist`), the same way DBeaver import works today.
- Let many connections share one **SSH profile** (bastion host, user, key or password) and one **credential profile** (username + password), so a changed key or rotated password is updated once.

**Architecture:**
- **Parsers.** The importers become one headless module family: `src/connection_import.rs` keeps DBeaver, and `src/connection_import/{datagrip,tableplus}.rs` add two parsers that return the same `ImportReport` (connection_import.rs:33). The UI's DBeaver apply loop (`Tabular::import_dbeaver_connections`, window_egui/connection_mgr.rs ~:1144) is generalised into one `apply_import(report, source)`.
- **Profiles storage.** Profiles live in `connections.db` (new tables `ssh_profiles`, `credential_profiles`). Their secrets go into `secrets.rs` under new names.
- **Profiles on a connection.** A connection stores only `ssh_profile_id` / `credential_profile_id`. The profile values are copied into the in-memory `ConnectionConfig` when it is loaded (`pool::load_connection_by_id`, pool.rs:1105, and `sidebar_database::load_connections` :804). That keeps every consumer of `ConnectionConfig` (SSH tunnel, pools, MsSQL options) unchanged.

**Tech Stack:** Rust 2024, `roxmltree` 0.20 (already in `Cargo.lock`, add it as a direct dependency with the same version; read-only XML DOM), serde_json, sqlx-sqlite (local cache), `secrets.rs` (ChaCha20-Poly1305 vault).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 8 ("Impor koneksi DataGrip dan TablePlus; profil SSH dan kredensial pakai-ulang"). Gap §2.1 row "Impor koneksi hanya DBeaver; tidak ada profil SSH/kredensial pakai-ulang" (`src/connection_import.rs`).

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings and docs are in English. Icons come from `ICON_*`. Spacing and type sizes come from `style::tokens`.
- **Passwords are never imported** from DataGrip or TablePlus. Both keep them in the OS keychain; this follows the DBeaver rule at connection_import.rs:4-6. After the import, an info toast says so.
- Profile secrets (SSH password, SSH key passphrase if added, credential password) are stored only through `secrets::store_or_keep` / `set_secret`. The DB row stores `secrets::SECRET_SENTINEL`. Profiles are never serialized to agents, MCP, sync peers or `session.json`. This applies the AGENTS.md rule "Never serialize `ConnectionConfig` towards an agent" to profiles too.
- Deleting a profile that is still in use is refused, and the dialog lists the connections that use it. Deletion uses `style::confirm_dialog`.
- A failed save of a profile or a connection shows `toasts.error`. It is never reported as saved.
- Do not add a second SQLite (`libsqlite3-sys` pin). Do not add the `plist` crate. Binary plists are converted with `/usr/bin/plutil` on macOS only, through the existing `managed_policy::plist_to_json` (managed_policy.rs:147). Make it `pub(crate)`.
- File dialogs are gated `#[cfg(not(target_os = "ios"))]`.
- Each new command has a menu entry plus palette command (`app_menu.rs`; the DBeaver entry at :91, the palette at :189, the handler at :667).
- clippy `-D warnings`, rustfmt per file, `cargo test` green.

## Current state (verified on `wave-0`)

- **DBeaver import** (`src/connection_import.rs`, 280 lines):
  - `ImportedConnection { name, folder, dsn: deeplink::ParsedDsn, ssh: Option<SshTunnel> }` (:15).
  - `SshTunnel { host, port, username }` (:25).
  - `ImportReport { connections, skipped: Vec<(String, String)> }` (:33).
  - `parse_dbeaver(json) -> Result<ImportReport, String>` (:114).
  - `provider_type` (:51) maps provider names to `DatabaseType`.
- **UI apply** (`connection_mgr.rs` ~:1144-1258):
  - De-duplicates with `deeplink::find_matching_connection` (deeplink.rs:471).
  - Builds connections with `dsn.to_connection_config(Some(&name))` (deeplink.rs:417).
  - Uses the folder `DBEAVER_IMPORT_FOLDER`, sets the SSH fields, and saves with `sidebar_database::save_connection_to_database`.
- **ConnectionConfig** (models/structs.rs:2273) carries per-connection SSH fields: `ssh_enabled`, `ssh_host`, `ssh_port`, `ssh_username`, `ssh_auth_method: SshAuthMethod` (enums.rs:424), `ssh_private_key` (a path, used as `ssh -i`, ssh_tunnel.rs:299-301), `ssh_password`, `ssh_accept_unknown_host_keys`, `ssh_jump_host`.
- **Secrets**:
  - Read at pool.rs:1162-1175 with `secrets::resolve_readonly(connection_secret_name(id, "password"|"ssh_private_key"|"ssh_password"), stored)`.
  - Written at sidebar_database.rs:1206-1215.
  - The `connections` table is created at sidebar_database.rs:1682, with column migrations through `ALTER TABLE connections ADD COLUMN …` starting at :1726.
- **SSH tunnel:** the system `ssh`/`sshpass` (`ssh_tunnel::ensure_tunnel(&ConnectionConfig)` :452). No profile concept exists anywhere.

## Source formats (decided here; verify against real files in Task 1/2 Step 1)

**DataGrip `dataSources.xml`** (project `.idea/` or IDE `options/`):

```xml
<project version="4"><component name="DataSourceManagerImpl" format="xml" multifile-model="true">
  <data-source source="LOCAL" name="shop@localhost" uuid="…">
    <driver-ref>postgresql</driver-ref>
    <jdbc-url>jdbc:postgresql://localhost:5432/shop</jdbc-url>
    <user-name>app</user-name>                       <!-- sometimes only in dataSources.local.xml -->
    <ssh-properties><enabled>true</enabled><ssh-config-id>UUID</ssh-config-id></ssh-properties>
  </data-source></component></project>
```

- `dataSources.local.xml`, next to the main file, can carry `<user-name>` per `uuid`. Merge it when present.
- SSH configs live in `options/sshConfigs.xml` (`<sshConfig id host port username authType keyPath/>`). Read them when the user points at an IDE options folder.
- Driver refs to map: `postgresql`, `redshift`, `cockroach`, `mysql`, `mysql.8`, `mariadb`, `sqlite.xerial`, `sqlserver.ms`, `sqlserver.jb`, `mongo`, `redis`.
- JDBC URLs:
  - `jdbc:postgresql://h:p/db`, `jdbc:mysql://h:p/db`, `jdbc:mariadb://…`;
  - `jdbc:sqlite:/path`;
  - `jdbc:sqlserver://h:p;databaseName=db;encrypt=…`;
  - `jdbc:jtds:sqlserver://h:p/db`;
  - `mongodb://…`, `redis://…`.

**TablePlus `Connections.plist`** (macOS `~/Library/Application Support/com.tinyapp.TablePlus/Data/Connections.plist`) is an array of dicts. Read these keys:
- `ConnectionName`;
- `Driver` (`PostgreSQL`, `MySQL`, `MariaDB`, `SQLite`, `SQLServer`, `Redis`, `MongoDB`, `CockroachDB`, `Redshift`);
- `DatabaseHost`, `DatabasePort`, `DatabaseUser`, `DatabaseName`, `DatabasePath` (SQLite);
- `isOverSSH`, `ServerAddress`, `ServerPort`, `ServerUser`, `isUsePrivateKey`, `PrivateKeyPath` (the newer key name may be `ServerPrivateKeyName`; accept both);
- `GroupID`, plus `ConnectionGroups.plist` for group names when it is present next to the file.

The file can be an XML or a binary plist. Binary needs `plutil`, so it is macOS only. On other platforms the user is asked to export it as XML.

## Review Focus

1. **The same server appears in DataGrip and in an existing Tabular connection.** It is skipped as a duplicate (`find_matching_connection`), and the summary says "Skipped (already exists)". No second connection is created. Test: `datagrip_import_skips_existing` (Task 3).
2. **An imported SSH tunnel whose bastion already has a profile** (same host, port and user). The import links the existing profile instead of creating a duplicate. Ten imported connections behind one bastion end with exactly one profile. Test: `import_reuses_matching_ssh_profile` (Task 6).
3. **A changed profile password** reaches every linked connection on its next connect, because pools are rebuilt. Open pools of linked connections are evicted when the profile is saved, so no stale credentials keep working while the UI says otherwise. Test: `saving_profile_evicts_linked_pools` (Task 6).
4. **A profile secret cannot be read** (keychain locked or vault missing). Connecting fails with "SSH profile 'bastion' password unavailable". The tunnel is not tried with an empty password, and `secrets::take_notices` surfaces the notice. Test: `missing_profile_secret_fails_connect_clearly` (Task 5).
5. **A malformed or binary plist on Linux/Windows.** The error reads "This file is a binary plist; export TablePlus connections as XML or import on macOS". There is no panic and no partial import. Test: `binary_plist_off_macos_is_rejected` (Task 2).

---

### Task 1: DataGrip parser

**Files:**
- Create: `src/connection_import/datagrip.rs`. Move `src/connection_import.rs` to `src/connection_import/mod.rs` with `git mv` (no content change besides `mod datagrip; mod tableplus;`).
- Modify: `Cargo.toml` (`roxmltree = "0.20"` next to serde_json; keep the version that `Cargo.lock` already resolves, 0.20.0).
- Test: inline, with fixture XML strings.

**Interfaces:**
- Consumes: `ImportReport`, `ImportedConnection`, `SshTunnel`, `deeplink::{ParsedDsn, parse_dsn}`.
- Produces:
  ```rust
  pub fn parse_datagrip(main_xml: &str, local_xml: Option<&str>, ssh_configs_xml: Option<&str>) -> Result<ImportReport, String>;
  pub fn datagrip_files_near(path: &Path) -> (Option<PathBuf> /*local*/, Option<PathBuf> /*sshConfigs*/); // sibling dataSources.local.xml; ../options/sshConfigs.xml
  fn jdbc_to_dsn(driver_ref: &str, url: &str) -> Result<ParsedDsn, String>;
  ```
- Rules:
  - Folder name: `"Imported from DataGrip"`. The DataGrip `<folder>` grouping, when present, becomes a sub-folder `"Imported from DataGrip/<group>"`.
  - Unknown drivers are added to `skipped` with the reason "Unsupported driver <ref>".
  - Passwords are never read.

- [ ] **Step 1: Write failing tests:**
  - `parses_pg_mysql_sqlite_mssql_sources`;
  - `jdbc_sqlserver_properties_parse` (`databaseName`, port default 1433);
  - `local_xml_supplies_user_name`;
  - `ssh_config_is_attached_by_id`;
  - `unsupported_driver_is_skipped_with_reason`;
  - `malformed_xml_is_error`.
- [ ] **Step 2:** `cargo test --lib connection_import::datagrip` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --lib connection_import` (DBeaver tests) → PASS.
- [ ] **Step 5:** Commit `feat(import): DataGrip data sources`.

### Task 2: TablePlus parser

**Files:**
- Create: `src/connection_import/tableplus.rs`
- Modify: `src/managed_policy.rs` (`plist_to_json` :147/:160 → `pub(crate)`)
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  pub fn tableplus_default_path() -> Option<PathBuf>; // macOS only, else None
  pub fn xml_plist_to_json(xml: &str) -> Result<serde_json::Value, String>; // dict/array/string/integer/real/true/false/date/data(base64 string)
  pub fn parse_tableplus(json: &serde_json::Value, groups: Option<&serde_json::Value>) -> Result<ImportReport, String>;
  pub fn load_tableplus_file(path: &Path) -> Result<serde_json::Value, String>; // "bplist00" magic → plist_to_json (macOS) or Err; else xml_plist_to_json
  ```
- Folder: `"Imported from TablePlus"` + `/<group name>`.

- [ ] **Step 1: Write failing tests:**
  - `xml_plist_to_json_types`;
  - `parses_tableplus_connections_with_ssh`;
  - `sqlite_uses_database_path`;
  - `group_names_become_subfolders`;
  - `binary_plist_off_macos_is_rejected` (`#[cfg(not(target_os = "macos"))]`; on macOS, assert that `load_tableplus_file` calls the plutil path by checking the magic detection helper `is_binary_plist(&[u8]) -> bool` instead);
  - `private_key_key_names_both_accepted`.
- [ ] **Step 2:** `cargo test --lib connection_import::tableplus` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(import): TablePlus connections`.

### Task 3: One import flow for all sources

**Files:**
- Modify:
  - `src/window_egui/connection_mgr.rs`: refactor `import_dbeaver_connections` (~:1144) into `import_connections(&mut self, source: ImportSource)` + `apply_import(&mut self, report: ImportReport, source: ImportSource) -> ImportSummary`. File reads and parsing run in `spawn_then`; the save happens on apply.
  - `src/window_egui/app_menu.rs`: Database menu `Item("Import Connections from DataGrip…", "Database: Import from DataGrip", None)` and `Item("Import Connections from TablePlus…", "Database: Import from TablePlus", None)` next to :91, plus palette texts and handlers.
- Test: inline in connection_mgr.rs (pure `ImportSummary` computation) and `NEW_COMMANDS`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum ImportSource { DBeaver, DataGrip, TablePlus }
  impl ImportSource { pub fn label(self) -> &'static str; pub fn folder(self) -> &'static str; pub fn default_path(self) -> Option<PathBuf>; }
  pub struct ImportSummary { pub added: usize, pub skipped_existing: usize, pub skipped_other: Vec<(String, String)>, pub failed: Vec<(String, String)> }
  pub(crate) fn plan_import(existing: &[ConnectionConfig], report: &ImportReport) -> (Vec<usize> /*to add*/, usize /*dupes*/); // pure
  ```
- A failed save of one connection goes to `failed`, and the rest continue. The summary toast shows the counts, plus a single info toast: "Passwords were not imported; enter them when you first connect."

- [ ] **Step 1: Write failing tests:**
  - `datagrip_import_skips_existing` (`plan_import` with an existing matching DSN);
  - `plan_import_keeps_order`;
  - the menu commands in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib connection_mgr app_menu` → FAIL.
- [ ] **Step 3:** Implement. DBeaver keeps working through the same path.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(import): one import flow for DBeaver, DataGrip and TablePlus`.

### Task 4: Profile model and storage

**Files:**
- Create: `src/connection_profiles.rs` (headless; `pub mod connection_profiles;` in lib.rs)
- Modify: `src/sidebar_database.rs`
  - schema: `CREATE TABLE IF NOT EXISTS ssh_profiles (...)` and `credential_profiles (...)` next to :1682;
  - migrations `ALTER TABLE connections ADD COLUMN ssh_profile_id INTEGER DEFAULT NULL` and `… credential_profile_id INTEGER DEFAULT NULL` in the list at :1726+.
- Modify: `src/models/structs.rs` (`ConnectionConfig` :2273: `#[serde(default)] pub ssh_profile_id: Option<i64>`, `#[serde(default)] pub credential_profile_id: Option<i64>`; Default impl ~:2323)
- Test: inline (SQLite in-memory pool)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub struct SshProfile { pub id: Option<i64>, pub name: String, pub host: String, pub port: String, pub username: String,
      pub auth_method: SshAuthMethod, pub private_key_path: String, pub password: String /* in memory only */,
      pub jump_host: String, pub accept_unknown_host_keys: bool }
  #[derive(Clone, Debug, PartialEq)]
  pub struct CredentialProfile { pub id: Option<i64>, pub name: String, pub username: String, pub password: String /* in memory only */ }
  pub fn ssh_secret_name(profile_id: i64) -> String;        // "ssh_profile:<id>:password"
  pub fn credential_secret_name(profile_id: i64) -> String; // "credential_profile:<id>:password"
  pub async fn list_ssh_profiles(pool: &SqlitePool) -> Result<Vec<SshProfile>, String>;       // password resolved via secrets::resolve_readonly
  pub async fn save_ssh_profile(pool: &SqlitePool, p: &SshProfile) -> Result<i64, String>;   // secret via store_or_keep; row stores sentinel
  pub async fn delete_ssh_profile(pool: &SqlitePool, id: i64) -> Result<(), ProfileInUse>;  // Err lists connection names using it
  pub async fn list_credential_profiles(pool: &SqlitePool) -> Result<Vec<CredentialProfile>, String>;
  pub async fn save_credential_profile(pool: &SqlitePool, p: &CredentialProfile) -> Result<i64, String>;
  pub async fn delete_credential_profile(pool: &SqlitePool, id: i64) -> Result<(), ProfileInUse>;
  #[derive(Debug, thiserror::Error)] #[error("Profile is used by: {}", .0.join(", "))] pub struct ProfileInUse(pub Vec<String>);
  pub fn find_matching_ssh_profile<'a>(profiles: &'a [SshProfile], host: &str, port: &str, username: &str) -> Option<&'a SshProfile>;
  ```

- [ ] **Step 1: Write failing tests:**
  - `save_and_list_ssh_profile_keeps_secret_out_of_row` (the row's password column equals `SECRET_SENTINEL`; run under `TABULAR_DISABLE_KEYRING=1` with a temp data dir, as the existing secrets tests do);
  - `delete_in_use_profile_is_refused`;
  - `find_matching_ssh_profile_is_case_insensitive_on_host`;
  - `connection_config_serde_defaults_profile_ids`.
- [ ] **Step 2:** `cargo test --lib connection_profiles` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(profiles): SSH and credential profiles storage`.

### Task 5: Apply profiles when a connection is loaded

**Files:**
- Modify:
  - `src/connection/pool.rs`: `load_connection_by_id` (:1105) and the row → config mapping near :1145-1175 select `ssh_profile_id`/`credential_profile_id` and call `apply_profiles`.
  - `src/sidebar_database.rs`: `load_connections` (:804) does the same; save (:1206-1215) persists the ids.
  - `src/connection_profiles.rs`.
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  /// Salin nilai profil ke config. Error bila profil hilang atau rahasianya tidak bisa dibaca.
  pub fn apply_profiles(cfg: &mut ConnectionConfig, ssh: Option<&SshProfile>, cred: Option<&CredentialProfile>) -> Result<(), String>;
  ```
- Rules:
  - The SSH profile overwrites `ssh_enabled = true` and the `ssh_host`/`ssh_port`/`ssh_username`/`ssh_auth_method`/`ssh_private_key`/`ssh_password`/`ssh_jump_host`/`ssh_accept_unknown_host_keys` fields.
  - The credential profile overwrites `username`/`password`.
  - A password auth profile whose secret resolves to an empty string → `Err("SSH profile '<name>' password unavailable")`.
  - The connection form shows the profile values read-only when a profile is linked.

- [ ] **Step 1: Write failing tests:**
  - `apply_ssh_profile_overrides_fields`;
  - `apply_credential_profile_sets_user_and_password`;
  - `missing_profile_secret_fails_connect_clearly`;
  - `unlinked_connection_is_unchanged`.
- [ ] **Step 2:** `cargo test --lib connection_profiles` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Then `cargo test --lib connection::` → PASS.
- [ ] **Step 5:** Commit `feat(profiles): connections use their linked profiles`.

### Task 6: Profiles UI, connection form picker, import linking

**Files:**
- Create: `src/window_egui/profiles_ui.rs` (window "SSH & Credential Profiles": list, add/edit/delete, "Used by N connections")
- Modify:
  - The connection form (the file holding the SSH section of the connection dialog; locate it with `grep -rn "ssh_jump_host" src/window_egui`). Add a "Profile" combo above the SSH fields ("None" + profiles) and a "Credentials" combo above username/password. When a profile is selected, the fields are disabled and show its values.
  - `src/window_egui/connection_mgr.rs` `apply_import`: for each imported SSH tunnel, link a `find_matching_ssh_profile` match, or create one profile named `<user>@<host>` per distinct triple.
  - On profile save, evict the pools of every linked connection through the existing pool-eviction helper (the one used when a connection is edited; find it in `connection_mgr.rs` with `grep -n "connection_pools.remove\|evict" src/window_egui/connection_mgr.rs src/connection/pool.rs`) and shut down their tunnels (`ssh_tunnel::shutdown_by_id`).
  - `app_menu.rs`: Database menu `Item("SSH & Credential Profiles…", "Database: Manage Profiles", None)`.
  - `src/window_egui/settings_index.rs`: index the window's labels (Wave 1D settings search).
- Test: inline pure helpers and `NEW_COMMANDS`

**Interfaces:**
- Produces:
  - `pub(crate) fn linked_connection_ids(connections: &[ConnectionConfig], ssh_profile_id: Option<i64>, cred_profile_id: Option<i64>) -> Vec<i64>` (pure);
  - `pub(crate) fn profiles_for_import(existing: &[SshProfile], report: &ImportReport) -> (Vec<SshProfile> /*new*/, Vec<Option<usize>> /*per connection: index into existing+new*/)` (pure).

- [ ] **Step 1: Write failing tests:** `import_reuses_matching_ssh_profile` (ten connections behind one bastion plus one existing profile → zero new profiles, all linked), `import_creates_one_profile_per_bastion`, `saving_profile_evicts_linked_pools` (using `linked_connection_ids`), and the menu command in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib profiles_ui connection_mgr app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui` → PASS.
- [ ] **Step 5:** Manual check:
  1. Create the SSH profile "bastion" and link two PG connections.
  2. Change the profile key path → both reconnect through the new key.
  3. Delete the profile → refused with both names.
- [ ] **Step 6:** Commit `feat(profiles): manage profiles and link them from connections and imports`.

### Task 7: Docs

**Files:**
- Modify: `docs/USER_GUIDE.md` (connections: import sources, where the files are, passwords not imported; profiles), `docs/WHATS_NEW.md`, `docs/PLATFORM_INTEGRATION.md` (if it lists import sources), `AGENTS.md` (Secrets row: profile secret names).

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(import): DataGrip, TablePlus and connection profiles`.

---

## Self-review notes

- Spec coverage: DataGrip → Tasks 1 and 3; TablePlus → Tasks 2 and 3; reusable SSH profiles → Tasks 4-6; reusable credentials → Tasks 4-6.
- Not in scope:
  - Sync of profiles to the team vault (`src/sync/`). Profiles stay personal; this is listed as an open decision.
  - Importing passwords through the DataGrip/TablePlus keychain entries.
