# Platform integration

Deep links, CLI, OS automation, localization, updates, and privacy controls.

## `tabular://` links

| Link | Effect |
|---|---|
| `tabular://open?connection=<id or name>[&database=<db>][&table=<table>]` | Opens a saved connection in a new query tab, or opens the table. |
| `tabular://query?connection=<id or name>&sql=<percent-encoded>[&database=<db>][&run=1]` | Opens a new query tab containing the SQL. `run=1` shows a confirmation dialog first. A link never runs SQL on its own. |
| `tabular://import?url=<percent-encoded DSN>[&name=<name>]` | If a saved connection points at the same server and database, opens it. Otherwise opens the New Connection form, prefilled. |

- `connection` accepts the numeric id, the name, or `Folder/Name`. Names are case-insensitive.
- A raw DSN can be used anywhere a link is accepted. Supported schemes: `postgres://`, `postgresql://`, `mysql://`, `mariadb://`, `sqlite:///abs/path.db`, `sqlserver://` (also JDBC `;key=value` style), `redis://`, `rediss://`, `mongodb://`, `mongodb+srv://`.
- Links are capped at 256 KiB.
- If the app is still loading its connection list, a link is retried for up to 10 seconds.

How a link reaches the app:

- **macOS**: through an Apple Event, with the scheme registered in `Info.plist`. This covers both the `cargo bundle` and Xcode builds.
- **Linux**: through `tabular.desktop` (`MimeType=x-scheme-handler/tabular`, `Exec=tabular %u`). This also applies to the Flatpak build. After installing, run `xdg-mime default tabular.desktop x-scheme-handler/tabular` if another app has claimed the scheme.
- **Windows**: the MSI registers `HKLM\Software\Classes\tabular`.
- **Running instance**: a second process hands the URL to the running window, then exits. The hand-off uses `127.0.0.1` plus a random token stored in `<data dir>/instance.json`, which has `0600` permissions on Unix.
- **iOS/iPadOS**: the scheme is registered in `apple/ios/Info.plist`, and URLs are received by the app delegate. This means the Shortcuts **Open URLs** action can drive Tabular.

## CLI

```bash
tabular open "tabular://open?connection=Local"
tabular open postgres://app:secret@localhost:5432/app
tabular connections          # human-readable list
tabular connections --json   # id, name, type, host, port, database, folder, environment
```

`tabular connections` never prints passwords.

### Query, schema and export from the terminal

These commands use your saved connections, so credentials stay in the OS keychain. They
start no GUI and no MCP session.

```bash
tabular query --conn "SuperHub" "SELECT count(*) FROM notifications" --format json
tabular query --conn "Voltunes Breeding - ITB" --file ./report.sql --format csv
echo "SELECT 1" | tabular query --conn 12 -           # SQL from stdin
tabular query --conn Prod/SuperHub --db analytics "SELECT ..." --limit 50 --timeout 10 -q

tabular schema --conn "SuperHub"                       # tables and views
tabular schema --conn "SuperHub" --table notifications  # columns, FKs, indexes, referenced by
tabular schema --conn "SuperHub" --table notifications --ddl
tabular schema --conn "SuperHub" --databases --format json

tabular export --conn "SuperHub" --sql "SELECT * FROM notifications LIMIT 100" --out notifications.csv
tabular export --conn "SuperHub" --table notifications --out notifications.parquet
tabular export --conn "SuperHub" --file report.sql --out - --format ndjson | jq .
```

- `--conn` takes an id, a name (exact, then case-insensitive, then a unique substring), or
  `folder/name`. If more than one connection matches, the command lists them and stops.
- `query --format`: `table` (default), `json`, `ndjson`, `csv`, `tsv`, `markdown`. In JSON,
  SQL NULL is `null`, and the text `'NULL'` stays a string. Write statements print the number
  of affected rows (`{"affected_rows": n}` in JSON).
- `export --format`: `csv`, `tsv`, `json`, `ndjson`, `markdown`, `html`, `xml`, `xlsx`,
  `parquet`, `sql` (INSERT statements). When you leave it out, the format comes from the
  `--out` extension. An existing file is only overwritten with `--force`.
- Limits: `query` fetches at most 1,000 rows by default and `export` 100,000 (`--limit`, up to
  1,000,000). The statement timeout is 60 s for `query` and 300 s for `export` (`--timeout`). A
  cut-off result prints a warning on stderr.
- Results go to stdout. Notices and warnings go to stderr. `-q` drops the row-count footer and
  the export summary. The exit code is 1 on any error or refusal.

**Access rules.** The CLI is treated as an agent client named `tabular-cli` (see
[MCP.md](MCP.md#agent-access-per-connection)):

- Reads always run read-only.
- Writes follow the connection's agent access level (default **Read only**, which refuses
  them) and its Safety mode (a **Read-only** connection blocks them).
- When a statement needs approval, the command waits for you to approve it in the Tabular
  window. Without a running window, it is refused.
- `export` only runs statements that read data.
- Every command is recorded in the agent Activity Log.

On macOS, when you run `open` from the binary inside the `.app`, it launches the bundle through LaunchServices instead of tying the GUI to the terminal.

### Mock server

`tabular mock` serves an API collection from its saved response examples until
Ctrl+C (see [HTTP API: Mock server](HTTP_API_REPOSITORY.md#mock-server)):

```bash
tabular mock "Shop API"                 # collection name or id, or a project name or id
tabular mock Shop --port 4011 --no-cors
tabular mock Shop --host 0.0.0.0        # other devices on the network; prints a warning
```

- It listens on `127.0.0.1:4010` unless you pass `--port` or `--host`.
- Each request prints one line, such as `GET /users/1 -> 200 (200 OK)`.
- The exit code is 1 when the collection is not found or the port is in use.

### API documentation

`tabular docs` writes documentation for a project's API collection (see
[HTTP API: API documentation](HTTP_API_REPOSITORY.md#api-documentation)):

```bash
tabular docs Shop --out api.html                      # project name or id
tabular docs Shop --env Staging --out docs/api.md     # fill {{variables}} from Staging
tabular docs Shop --workspace "Shop API v2" --out api.pdf
```

- The format follows the extension of `--out`: `.html`, `.md`, `.pdf` or `.json`.
- `--no-examples` and `--no-flows` leave out saved examples and business flows.
- Tokens, passwords, cookies and secret variables are never written; the
  keychain is not read.

### Migrations

`tabular migrate` shows and applies a project's numbered SQL migrations (see
[Projects: Migrations](PROJECTS.md#migrations)) on a saved connection:

```bash
tabular migrate status --connection "Shop dev" --project Shop
tabular migrate status --connection "Shop dev" --project Shop --check   # exit 1 when pending (CI)
tabular migrate status --connection 12 --project Shop --json
tabular migrate up --connection "Shop dev" --project Shop --to 7 --yes
tabular migrate down --connection "Shop dev" --project Shop --steps 1 --yes
```

- `--project` picks the migrations folder; without it the command uses
  `<query folder>/Migrations`. `--database` picks another database on the server.
- `up` and `down` run DDL, so they need the **Agent** access level for
  `tabular-cli` on that connection. Every `up` and `down` needs `--yes`
  (without it the command prints the plan and refuses), on every environment
  including Production. The connection's Safety mode still applies: Read-only
  refuses, and a Safety mode or environment that cannot be read refuses too.
- `up` and `down` are recorded in the agent Activity Log (refused, failed or
  done).
- A migration that was edited after it was applied, or that failed halfway on
  MySQL, stops `up` and `down` until you resolve it in the Migrations tab.
- The exit code is 1 when a migration fails, the run is refused, or
  `status --check` finds pending migrations.

### ddev

Copy `integrations/ddev/commands/host/tabular` into `.ddev/commands/host/`, or install it with `ddev add-on get`. Then run `ddev tabular` to open the project database. See `integrations/ddev/README.md`.

### Raycast

`integrations/raycast/` provides two commands:

- **Search Connections**: open a connection, start a new query, or copy a deep link.
- **Open Database URL**

To install, run `npm install && npm run dev` in that folder. Before publishing, set the `author` field in `package.json`.

## AppleScript (macOS)

The dictionary is in `apple/macos/Tabular.sdef` and is bundled as `Contents/Resources/Tabular.sdef`.

```applescript
tell application "Tabular"
    open connection "Local" database "app" table "users"
    new query "select count(*) from orders" connection "Prod" -- opens a tab, does not run
    open deep link "postgres://app@localhost/app"
    connection names
end tell
```

`open location "tabular://..."` also works.

## Handoff (macOS)

Handoff is off by default. Turn it on in **Preferences > Privacy > Handoff**.

When it is on, the active tab is advertised as activity type `id.tabular.database.query`, whose payload is a `tabular://` link:

- If the SQL is 2,000 characters or shorter, the link includes the SQL.
- If it is longer, the link only includes the connection.

The receiving Mac or iPad opens the link like any other link. Handoff only works when all of the following are true:

- the app is signed with a Team ID;
- `NSUserActivityTypes` is listed in `Info.plist`;
- both devices use the same Apple Account.

## Touch ID (macOS)

To set it up:

1. In **Preferences > Cloud Sync**, with the vault unlocked, turn on **Offer Touch ID to unlock the vault**.
2. The next time you unlock with your passphrase, it is stored in the macOS Keychain.
3. From then on, the unlock form shows **Unlock with Touch ID**.

Security note: the `keyring` crate cannot attach a biometric access-control policy. Touch ID therefore gates Tabular's own read of the Keychain item, but the item itself is protected by the login keychain. Turning the option off deletes the stored passphrase.

## Language

Choose the language in **Preferences > Appearance > Language**. Available languages are English, Bahasa Indonesia, 한국어, Türkçe, Tiếng Việt and 简体中文. The default follows the system language.

For Korean and Chinese, Tabular loads a system CJK font as a fallback:

- macOS: Apple SD Gothic Neo or Hiragino Sans GB
- Windows: Malgun Gothic or Microsoft YaHei
- Linux: Noto Sans CJK, WenQuanYi or Nanum

Coverage so far:

- Translated: Preferences navigation, the Updates, Privacy and Language pages, the update notification, the sidebar sections, deep-link dialogs, environment labels, and Touch ID.
- Still in English: the rest of the UI.

To add a string, wrap the literal in `crate::i18n::tr("...")` and add a row to `crates/tabular-core/src/i18n/tables.rs`. A unit test checks that every language has the row and that the `{}` placeholders match.

## Updates

In **Preferences > Updates**:

- **Download updates in the background** is on by default. When it is off, you only get a notification.
- **Install when quitting**: on macOS, the staged `.app` replaces the installed one after Tabular exits, without relaunching. On Linux and Windows, the binary is already replaced during staging.
- **Skip This Version**: available from the update notification.

## Managed policy (MDM / fleet)

Tabular reads the first policy file it finds, in this order:

1. `$TABULAR_POLICY_FILE`
2. macOS: `/Library/Managed Preferences/<user>/id.tabular.database.plist`
3. macOS: `/Library/Managed Preferences/id.tabular.database.plist` (a configuration profile with payload domain `id.tabular.database`)
4. macOS: `/Library/Application Support/Tabular/policy.json`
5. Linux: `/etc/tabular/policy.json`
6. Windows: `%ProgramData%\Tabular\policy.json`

Example policy:

```json
{
  "disableUpdateCheck": false,
  "automaticDownload": true,
  "installOnQuit": true,
  "minimumVersion": "1.1.0",
  "disabledNetworkCategories": ["ai", "map_tiles"],
  "language": "id"
}
```

Any value you set overrides the user's choice, and the matching control is disabled in the UI with the note "Managed by your organization".

## Privacy

**Preferences > Privacy** lists every connection Tabular makes outside your databases. Each category has a toggle, except where noted:

| Key | What | Default |
|---|---|---|
| `update_check` | GitHub releases API | on |
| `update_download` | Release asset download | on |
| `cloud_sync` | Sync server, only while signed in (sign-in, vault, teams) | on |
| `ai` | Configured AI provider (API backend) | on |
| `map_tiles` | OpenStreetMap tiles for the Map view | on |
| `handoff` | Apple Handoff (macOS only) | off |

The page also lists the connections that you always start yourself and that have no toggle: database servers, HTTP client requests, CLI agents, and links opened in the browser.

A blocked request fails with a message that names the setting responsible. The page shows a log of the last 200 requests in the current session, recording only host and path; query strings and credentials are removed.

## Connection environments

Right-click a connection and choose **Environment** to set Production, Staging, Development, Testing or Local.

- The environment shows as a colored strip on query tabs, as a badge next to the connection picker, and in the deep-link Run confirmation.
- Without an explicit value, the environment is guessed from words in the connection name, for example `prod`, `staging`/`uat`/`preprod`, `dev`, `qa`/`test`, `local`.
- The value is stored in the local `connection_environment` table and is not synced.

## iPhone layout

Tabular runs on iPhone with the same features as on iPad. A phone shows one thing at a time:

- The activity bar sits at the bottom edge in portrait and at the left in landscape, where it scrolls.
- The sidebar and the AI Assistant open as full pages over the tab. Opening a table, query or other tab closes them; tapping a connection keeps the tree open so you can browse it.
- Dialogs take the screen width and scroll when they are longer than the screen. Preferences has a page picker at the top instead of the list on the left.
- The result toolbar and footer scroll sideways. So do tabs with a column layout, such as Integration Tests, Security Audit and Git, in portrait.
- The status bar is hidden. Notifications and background tasks stay in the **View** menu.
- While you type, the results are hidden; in landscape the menu and the activity bar are too.

The same rules apply to an iPad window as small as a phone.

## iPad layout

When the window is narrower than 700 pt (Slide Over, Split View or a small Stage Manager window), Tabular hides the sidebar and the AI panel and folds the menus into one button. Below 500 pt the activity bar moves to the bottom edge. Everything comes back when the window is wide enough again. Between 700 and 1000 pt (an iPad in portrait) only one of the sidebar and the AI panel is open at a time.

The sidebar, dialogs and Preferences are limited to the window width. You can still open the sidebar by hand while the window is narrow. Opening a result or tab "in a floating panel" keeps it inside the app window; iPadOS windows are not created.

## iPhone and iPad input

- **Touch**: one finger scrolls lists and the result grid. Tap **Select** in the grid toolbar to drag across cells or add rows. Long-press opens the same menu as a right click.
- **Hardware keyboard**: the shortcuts from Help > Keyboard Shortcuts work, including arrows, Esc and held-down keys.
- **On-screen keyboard**: a row with Tab, Esc, arrows and SQL symbols sits above it (Preferences > Show key row above keyboard). The keyboard pushes the content up, so the field you type in stays visible. Autocorrect and smart quotes are off in the SQL editor; dictation and CJK composition work.
- **Trackpad and mouse**: pointer, two-finger scrolling and right click are supported.

## iPhone and iPad files

- **Open / Import** uses the system document picker (Files, iCloud Drive, external drives). Picked files are copied into the app, so the original is never modified. Folders you pick (for example a data directory) stay available after the app restarts, until you move or delete them.
- **Save / Export** writes the file to **Files › On My iPhone / On My iPad › Tabular** and then opens the share sheet, so you can send it to another app, AirDrop it or save it elsewhere. An existing name gets a ` (2)`, ` (3)` suffix.
- **Background**: open tabs and unsaved queries are saved when you leave the app, because iPadOS may close it at any time.

## Not available on iPhone and iPad

iOS and iPadOS do not let an app start other programs, so these features exist only on a computer and are not listed in the menus there: local terminals, SSH file browser, tunnel commands, password commands, local Git repositories, CLI AI agents, the mock server, the MCP server, and backup or restore of anything except SQLite. Pull and merge request review over the GitHub and GitLab APIs, HTTP requests and the HTTP API AI backends do work. The terminal panel works with SSH sessions, and Merge & Fix/Repair runs on a repair host (`docs/GIT_CLIENT.md`).

SSH tunnels do work: on iPhone and iPad they run inside Tabular instead of through the `ssh` program (`docs/adr/0075-in-process-ssh-tunnel-ipad.md`). Differences from a computer:

- Import the private key from Files or paste it, and enter its passphrase if it has one. Both are kept in the Keychain. Ed25519, ECDSA and RSA keys work. If a key is refused because of its format, convert it on a computer with `ssh-keygen -p -f KEYFILE`.
- `~/.ssh/config`, the SSH agent, hardware keys and host certificates are not used. Jump hosts sign in with the same key or password as the SSH server; separate several with commas.
- The first time you connect, Tabular shows the server's fingerprint and asks you to trust it. **Trust new servers** skips that question. If the key of a trusted server changes, Tabular always stops and shows both fingerprints.
- iOS closes connections while the app is in the background for long. The tunnel is opened again by the next query.

## Accessibility

Tabular renders its own UI (egui). On macOS, Windows and Linux the UI tree is exposed to screen readers through AccessKit. **iPadOS and Android are not covered yet**: VoiceOver and TalkBack do not see individual controls, only the window. AccessKit has no UIKit/Android backend at the time of writing; this will be enabled as soon as it exists upstream. Dynamic Type is approximated by the **Touch / tablet** UI mode in Preferences, which enlarges fonts and hit targets.
