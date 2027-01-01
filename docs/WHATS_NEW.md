# What's New in Tabular

## 2.3.0

### Query results

- **Pin a result**: click the pin in the bar under the grid, or use
  **Database > Pin Result**. A pinned result stays when you run another query,
  and the new result opens in its own tab next to it, so you can compare the
  two.
- Results that load page by page, and tables opened from the sidebar, can be
  pinned too: the page in view is kept when the next query or a refresh
  replaces it.
- Running a query from Quick Open, a foreign key link or a Redis key now
  replaces the previous result of that tab, as the Run button does, unless it
  is pinned.

## 2.2.0

### Editor

- **Vim mode** (Edit > Vim Mode, or Preferences > Labs): Normal, Insert,
  Visual and Visual Line modes, motions with counts, operators with motions
  and text objects (`ciw`, `di(`, `ca"`), named registers and the system
  clipboard (`"+y`), and `.` to repeat the last change.
- **Run variants**: run without the row limit, run with EXPLAIN, and run
  statements in a new result tab.
- Result tabs: open a query result in its own window as a snapshot, with a
  filter and Copy as TSV.

### Windows and layout

- **Move Tab to New Window**: HTTP, diagram, Git, compare, test, audit,
  migrations, mock server and file tabs can live in their own window, for
  example on a second screen.
- Hide the activity bar tools you don't use (right-click the activity bar).
- Every dialog now has the same frame, title and close button, and Esc
  closes it.

### Preferences

- **Labs** page for features that are new or still changing.
- **Custom themes** from JSON files in the themes folder.
- **Performance Overlay** (View menu) shows how long each UI update takes;
  the setting is remembered.

### Merge Review

- **Merge & Fix/Repair**: merges the request, pulls the target branch and opens
  Claude Code in the Terminal panel to fix the findings of the AI review. It can
  also run on another machine over SSH (**Git: Repair Host…**), which is how it
  works on iPad.
- Select several requests with Cmd/Ctrl and Shift and merge or close them
  together.
- **Changed default:** "Assigned to me" now lists only requests of repositories
  in your Git sidebar. Click the filter icon in the list header to see all.
- Search the contents of the diff, drag the panels to resize them, and move the
  AI panel to the bottom.
- AI reviews describe each finding in full: where, when it happens, its impact,
  how to fix it and how to verify the fix. If a backend fails, the next one you
  enabled takes over.
- Format buttons and Cmd+Enter / Ctrl+Enter in the comment boxes.

### SSH sessions in the terminal

- **Tools > New SSH Session…** opens a saved SSH profile in the terminal panel,
  also on iPad, iPhone and Android.

### Connections

- Credential profiles can run a password command (1Password, Vault, RDS IAM).
- Connections can use a tunnel command (kubectl, SSM, cloudflared) instead of
  SSH.
- SSH tunnels work on iPhone and iPad, with a password or a private key
  (Ed25519, ECDSA or RSA, with or without a passphrase) and through jump hosts.
  Import the key from Files or paste it; it is kept in the Keychain. Tabular
  shows a server's fingerprint before it connects the first time and stops when
  the key has changed.

### iPhone

- Tabular now runs on iPhone. The activity bar moves to the bottom, and the
  sidebar and the AI Assistant open as full pages that close when you pick
  something.
- Dialogs fit the screen and scroll when they are longer than it. Toolbars,
  the result footer and wide tool tabs scroll sideways.
- In landscape with the keyboard open, only the tabs, the editor and the touch
  key row stay on screen.

### iPad

- Hardware keyboard shortcuts, arrow keys and Esc work, and copy and paste go
  through the iPad clipboard.
- **Touch key row** above the on-screen keyboard with Tab, arrows and SQL
  symbols (Preferences > Editor). Autocorrect no longer changes your SQL, and
  the keyboard no longer covers the field you type in.
- One finger scrolls the result grid; selecting cells is a separate mode.
  Menus, tab buttons and resize handles are large enough for a finger.
- Trackpad and mouse: pointer, scrolling and right click.
- Exports open the share sheet, and folders you picked stay available after a
  restart.
- Your tabs and unsaved queries are saved when the app goes to the background.
- Narrow windows (Split View, Slide Over, Stage Manager) get a compact layout.
- In portrait, the sidebar and the AI Assistant take turns, so the editor keeps
  a usable width.
- Commands that need a computer, such as the terminal or local Git, are no
  longer listed.

### Fixes

- View > Command Palette opens the full list again; it used to open empty.
- Dev Toolbox shows its fields below the tool title again instead of to the
  right of it.
- New query tabs opened from the menu or the palette have a title.
- Opening a table while its connection is still being made loads the rows; the
  tab used to stay empty until you refreshed it.
- Formatting a large SQL file is about 5 times faster.
- AI reviews through an API key are no longer cut off after about 1,000 tokens
  or 30 seconds.
- Clicking the title of a merge request in the list opens it.
- Self-hosted GitLab addresses with a port are matched to your local clone.
- `cw` on a one-letter word no longer changes the next word too.
- Moving a line with Alt+Up/Down next to non-ASCII text moves the right line.

## 1.18.0

### Liquid Glass

- A new glass look, on by default: rounded glass cards and dialogs with soft
  shadows, capsule buttons, tabs and search fields, and a lighter backdrop
  behind dialogs.
- On macOS the sidebar, activity bar, menu bar and status bar are translucent
  and blur the desktop behind the window. Editors, result grids and diagrams
  stay solid so dense data reads as before.
- Turn it off in **Preferences > Appearance > Liquid Glass** or with
  **View > Liquid Glass**. macOS falls back to solid surfaces when
  **Reduce transparency** is on in System Settings > Accessibility > Display.

### A clearer Welcome tab

- Start actions are cards that say what each one does.
- The guides are a slider of illustrated cards: use the arrows, the dots or a
  horizontal swipe on the trackpad.
- The editor tab bar is shorter, and the status bar is no longer cut off at
  the bottom of the window.

### A redesigned Project Home

- Choosing a project in the project switcher opens its Project Home, and the
  Home icon is now the first item in the activity bar.
- Project Home now opens with summary tiles: connections, cloned repositories,
  test suites, the security audit verdict, data health and API test coverage.
- Cards have counts and their action in the header, rows are clickable along
  their whole width, and verdicts, environments and HTTP methods are
  colour-coded. Endpoints without tests show a coverage bar.

### Scheduled audits, audit trend and team sharing

- **Project > Audit Schedule…** runs the Security Audit once a day while
  Tabular is open, with the rules only (no AI, no Active API tests, no
  Production probes). A notice appears when it finds new High or Critical
  findings. Use `tabular audit` from cron when the app is closed.
- A **Trend** section in the audit window plots open findings per severity
  across the last 50 runs, with new and fixed counts per run.
- Team Sync now shares a project's integration test suites, Data Health checks,
  accepted audit findings and the latest audit run. Secret variable values are
  sent empty, a suite with a literal secret is not shared (a notice tells you
  which), and schedules and AI settings stay personal.

### Active API tests in the Security Audit

- A new **Active API** scope sends crafted requests to find what passive
  checks cannot see: another user reading your objects (BOLA), sign-in and
  API rate limits, injection signals in query parameters, and privileged
  fields accepted on write (mass assignment).
- **Off by default and never on Production.** Allow it per environment by
  typing the environment's name; the permission ends after 90 days or when
  the environment changes. Account B's password stays in the keychain.
- At most 300 requests per run and 10 per second; the stage stops when the
  server looks unstable. Only status codes, header and key names are kept,
  never response bodies or the other account's data.
- Project > Active API Tests…, or `tabular audit --active` once allowed in the
  app. The MCP tool never runs active tests.

### Import from DataGrip and TablePlus; SSH and credential profiles

- Database > Import Connections from DataGrip… and from TablePlus… add the
  connections you do not have yet, like the DBeaver import. Passwords are
  never imported.
- SSH & Credential Profiles (Database menu): one bastion or one user name and
  password shared by many connections. Change it once and every linked
  connection uses the new values. Imported SSH tunnels are linked to a
  matching profile, or get one profile per bastion.

### SSH file browser

- **Browse Files over SSH** from a connection's right-click menu in the sidebar,
  or Tools > Browse Files over SSH…, opens a Files window on the connection's
  SSH host with the same host, port, user, key or password, jump host and
  host-key setting as its SSH tunnel. Nothing to enter again.
- Go up, home, type a path, or click the breadcrumbs. Double-click a folder to
  open it and a file to open it in the File Viewer. Right-click for Download…,
  Rename… and Delete…; upload with the toolbar button or by dropping files on
  the window. Every upload, rename and delete asks first, and Production
  connections show a red banner.
- **Save back**: after you save an opened file, Tabular asks whether to upload
  it, and refuses when the file changed on the server since you opened it.
- **Open SSH Terminal** starts an `ssh` session to the same host in the
  terminal panel.

### OAuth 2.0 sign-in, JWT keys and Copy as Code

- **OAuth 2.0 Authorization Code (PKCE)**: sign in with your browser from the
  Auth tab, Edit Auth… of a folder or collection, or Tools > Get OAuth 2.0
  Token. Tokens refresh automatically before they expire and once after a 401,
  and are saved where the auth lives. Refresh tokens stay in the secret store.
- **JWT RS256/384/512 and ES256/384** with a PEM private key (paste it or Load
  from File…) and an optional Key ID. Keys in the wrong format get a message
  that says how to convert them.
- **Copy as Code for every auth type**: Digest, NTLM, AWS Signature, OAuth 1.0
  and OAuth 2.0 without a token now export in every language, and file uploads
  are included. Secrets become `YOUR_...` placeholders unless you tick Include
  secrets.

### WebSocket and Server-Sent Events requests

- **WebSocket** and **Server-Sent Events** are new request kinds in the method
  menu (also Tools > New WebSocket Request / New Server-Sent Events Request).
  They use the request's headers, auth, environment and cookies, and are saved
  and synced like other requests.
- A **live message log** shows sent and received messages or events with time,
  size, event type and id; filter it, expand a message, copy it. It keeps the
  newest 2,000 messages and is never saved.
- Send WebSocket messages from the **Message** tab. Reconnect an SSE stream
  with `Last-Event-ID`. Connecting to Production asks first.

### GraphQL editor

- **Query and variables editors** for GraphQL requests, with an operation name
  field. Tabular builds the JSON body; invalid variables block the send with a
  clear message. Older saved requests and Postman/Insomnia imports keep their
  variables.
- **Fetch Schema** (also Tools > Fetch GraphQL Schema) runs introspection with
  the request's URL, headers and auth. The schema stays in memory for the tab.
- **Autocomplete** for fields, arguments, type conditions and operation
  keywords (Ctrl+Space or while typing), and a searchable **Schema Explorer**
  that inserts a field at the cursor.

### Redis editing, streams and Pub/Sub

- The Redis query editor runs any command, with `redis-cli` quoting
  (`SET greeting "hello world"`) and several lines in order. Typing an
  unclosed quote shows diagnostic RDS6004.
- Edit Redis values in the browser: strings, hash fields, list items, set
  members and sorted-set scores, plus stream entries. Set or remove a TTL,
  rename a key without overwriting another one, and delete a key after a
  confirmation. Every change passes the connection's Safety mode.
- Values load page by page, so large lists and hashes no longer freeze the
  browser, and streams now show their entries.
- **Database > Redis Pub/Sub Monitor** subscribes to channels and patterns,
  keeps the last 2000 messages and can publish a message.

### Code folding and bookmarks

- Fold multi-line statements, `BEGIN … END` and `CASE … END` blocks, long
  parentheses and comments from the editor gutter; the cursor unfolds a region
  when it moves inside.
- Bookmark lines and jump between them; bookmarks follow the text as you edit.
- Folds and bookmarks are saved per tab. See Edit menu for the shortcuts.

### SQL Server users and blocking sessions

- **Database > Users and Privileges** now works on SQL Server: logins, database users, roles
  and grants. Create SQL logins, Windows logins and contained users; server
  and database roles are listed separately.
- **Database > Lock Tree** shows blocking chains on MySQL and MariaDB, and a **Locks**
  button lists the locks held or awaited by a session on PostgreSQL, MySQL
  and SQL Server. Tabular's own session cannot be killed by mistake.
- User commands follow the connection's Safety mode.

### Response history, compare and preview

- **History tab** in the REST client response: the last 20 responses of each
  saved request, with status, time and size. Click one to see it in Body,
  Headers and Raw; "Back to Latest" returns to the newest. Tokens, cookies and
  passwords are masked before a response is stored. Unsaved requests keep
  their history until the tab closes.
- **Compare responses**: check two responses (or one and compare it with the
  latest) to see what changed in status, headers and body. JSON key order is
  ignored. Tools > Compare Last Two Responses compares the two newest.
- **JSON tree**: switch the Body to Tree to fold objects and arrays, expand or
  collapse everything, search keys and values, and copy a path or value from
  the right-click menu.
- **Preview** images and SVG inside the app, and read the text of an HTML page.
  "Open in Browser" shows the full page in your default browser.

### Results, parameters and transactions

- **Stop keeps the rows**: Query > Stop Fetching (Cmd Shift .) or the Stop
  button stops reading a large result and keeps what is already loaded. The
  first 500 rows now show while the rest is still loading.
- **Parameters are bound**: values from the parameter dialog go to PostgreSQL,
  MySQL, SQLite and SQL Server as bound parameters, not as text in the SQL.
  History keeps `:name` and a `-- params:` line, never the values.
- **`{{KEY}}` before Safety mode**: environment variables are filled in before
  the Safety mode check, also in manual-commit tabs. An unknown or secret
  variable stops the query and is marked in the editor (SQL2011). The status
  bar shows the tab's environment.
- **Grid edits join the open transaction**: in a manual-commit tab, saving grid
  changes writes them inside the transaction under a savepoint, so a failed
  save undoes only itself and nothing is committed until you press Commit.
  Grid saves also follow the connection's Safety mode.

### Import and export API collections

- **Import OpenAPI 3 and Swagger 2** specs (JSON or YAML, from a file or a URL),
  **Insomnia** exports and **HAR** recordings from the APIs sidebar **+** menu,
  or from Tools > Import API Collection…, which detects the format.
- **Re-sync from OpenAPI** updates a collection when its spec changes and keeps
  your edits; operations removed from the spec move to "Removed from spec".
- **Export a collection** as Postman v2.1 or OpenAPI 3 from its context menu.
  Credentials stay out unless you ask for them.
- Imports never write tokens or passwords from the file, and never replace an
  existing collection with the same name.

### MongoDB queries and document editor

- MongoDB tabs run commands written as JSON: find (with `skip`), aggregate,
  count, distinct, insertOne/Many, updateOne/Many, replaceOne and
  deleteOne/Many. Results show as a grid with nested fields as columns.
  **Database > New MongoDB Query** opens a tab with a find template.
- **Edit, duplicate, insert and delete documents** from the result grid, in
  Extended JSON. The editor targets the exact `_id`, also when it is a string,
  number or UUID.
- Safety mode now understands MongoDB: reads run on Read-only connections,
  writes are confirmed or blocked like SQL, and an update, replace or delete
  with an empty filter asks first (Read-only blocks it).
- Agents can read MongoDB: MCP `run_query` runs find, aggregate, count and
  distinct commands. Writes from agents are refused, and `tabular query`
  does not run MongoDB yet.

### Variables and checks in the REST client

- **Dynamic variables**: `{{$uuid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`,
  `{{$randomInt}}`, `{{$randomEmail}}` and more get a fresh value on every send.
- **Scripts tab**: set variables before sending, save values from the response
  (`json:$.token`, `header:Location`, `cookie:session`) and add checks. The new
  Checks tab of a response shows what passed and what failed.
- **Session variables**: a saved value such as a login token is available to
  every request in the same collection until Tabular closes. It is never written
  to disk. See them with the Variables button in the URL bar or Tools > Show
  HTTP Variables.

### Mock server

- **Tools > Mock Server** serves a collection on `http://127.0.0.1:4010` from
  the examples saved on its requests, so your app can run before the backend
  exists. Pick an example with the `X-Mock-Example` header, `?__example=` or
  `X-Mock-Status`; CORS preflight is answered for you.
- **Save response as example** in the response bar of a saved request. Cookies,
  tokens and other secret headers are left out. OpenAPI imports bring their
  examples along.
- The server only starts when you press Start, listens on this computer unless
  you allow the network, and stops when you close the tab or quit. From a
  terminal: `tabular mock <collection>`.

### API documentation

- **Project > API Documentation…** writes documentation of a project's API
  collection: endpoints in collection order, saved example responses, business
  flows linked to their endpoints, and the servers and variables used.
- Preview it as Markdown, or export one self-contained HTML file (no scripts,
  nothing loaded from the network), Markdown, PDF or JSON.
- Tokens, passwords, cookies and secret variables are never included. From a
  terminal or CI: `tabular docs <project> --out api.html`.

### Terminal

- **View > Toggle Terminal** (Ctrl+Backtick, Cmd+Backtick on macOS, or the terminal button in the
  status bar) opens a terminal panel under the editor, in the active project's
  repository folder. Each project keeps its own sessions.
- `tabular test`, `tabular query` and `tabular migrate` in that terminal use
  the same data as the app.
- Ctrl+C, Ctrl+W and other Ctrl keys go to the shell while it has focus.
  Selection, copy, paste and 5000 lines of scrollback are supported. Every
  shell is ended when you quit Tabular.

### Dev Toolbox

- **Tools > Dev Toolbox** opens one tab with small offline tools: decode a JWT
  (and check an HS256/384/512 signature), Base64 and URL encode/decode, MD5 /
  SHA hashes and HMAC, UUID v4/v7 generate and inspect, Unix timestamp
  convert, a regex tester with highlighted matches, JSON to YAML and back, and
  a cron explainer with the next run times.
- Everything runs on your machine. The tab remembers which tool was open, never
  what you pasted into it.

### Generate Test Data

- **Database > Generate Test Data…** (also Project > Test Data… and
  "Generate Test Data…" on a table in the sidebar) fills one or more tables
  with fake rows that respect column types, NOT NULL, unique keys and foreign
  keys. Parent tables are filled first; existing rows can be referenced too.
- Values follow the column type and name (emails, phones, names, cities,
  prices, dates, enum values) and can be changed per column. Emails and URLs
  use `example.com`, phones the fictional 555 range.
- A seed makes the rows repeatable. The SQL is previewed before anything is
  written, everything runs in one transaction, and Cancel rolls it back.
  Production connections and Read-only Safety mode are refused.

### Environments Matrix

- **Project > Environments Matrix** shows every variable key of the project's
  environments and of the `.env` files in its repositories side by side.
  `.env.example` files show the keys that are expected.
- Findings list keys that are missing in an environment, empty values, a
  secret with the same value in Production and another environment, and
  secrets in `.env` files that are committed to git.
- Secret values are never shown unless you reveal one cell, and they are
  hidden again after 30 seconds. Copy a key to another project environment or
  move a plain value to the keychain from the right-click menu. `.env` files
  in repositories are never changed.

### Log viewer

- **File > Open Log File…** follows a log file in a tab. Only the last 10 MB
  is read when it opens (Load earlier reads further back), at most 200,000
  lines stay in memory, and new lines appear as they are written. Rotated and
  truncated files keep being followed without repeating lines.
- Toggle ERROR, WARN, INFO, DEBUG and TRACE; a stack trace stays with the line
  that started it. Filter by text or regular expression, Pause the view, and
  turn on Follow to stay at the newest line.
- File and line references in stack traces (Rust, Go, Node, Java, Kotlin,
  Python, PHP, Ruby) that match a file in the project's repositories are links:
  click one to open the file at that line in the File Viewer.
- The File Viewer has an Open as Log button for text files.

### Integration tests without scripting

- **Data-driven runs**: run a suite once per row of a CSV or JSON file
  (Settings > Data set…). Every column becomes a variable, cleanup runs after
  every row, and results show the row number.
- **Skip a step** when a variable or an earlier step's result matches a
  condition (`skip_if`).
- **Retry a step** a set number of times with a delay, backoff and the
  triggers you choose (no response, 5xx, 429, failed checks).
- **JSONPath** in checks and extracts: `[*]`, `..`, slices, unions and filters
  such as `$.items[?@.price < 10].id`.
- **matches JSON schema**: check a response, or part of it, against a JSON
  Schema; failures list the path and the problem, never the values.

### Contract tests and portable suites

- **OpenAPI contract**: point a suite at an OpenAPI 3.x or Swagger 2.0
  document (Settings > OpenAPI contract…, or Project > OpenAPI Contract…).
  Every response is checked: the operation and status must be documented and
  the body must match its schema. Choose whether a broken contract fails the
  step or is only a warning.
- **Contract coverage** in Results and in the reports: which documented
  operations the run exercised, which it did not, and calls to operations
  that are not in the contract.
- **Run suites in CI**: `tabular test export <suite> --out suite.json` writes
  a file without secrets (literal tokens become `{{variables}}`), and
  `tabular test run --file suite.json --env-file .env.ci --junit junit.xml`
  runs it on a machine without Tabular's data directory.

### Load tests

- **Load profile** on a read-only HTTP step: duration, ramp-up, virtual users
  and an optional target requests per second.
- **Run load test** (toolbar, or Project > Run Load Test) charts requests,
  failures and p95 latency per second while it runs, and checks `load:p95_ms`,
  `load:error_rate` and other `load:` targets.
- Reports gain a Load section; `tabular test run --load` runs load steps in CI.
- Load never runs on a Production environment, never on requests that change
  data, and ordinary runs skip load steps.

### Security Audit: dependencies, git history, Docker, TLS and SARIF

- **Vulnerable dependencies**: lockfiles (Cargo, npm, Yarn, pnpm, pip, Poetry,
  Pipenv, Go, Composer, Bundler) are checked against OSV. Turn on "Check
  dependencies online (OSV.dev)" in the setup, or use `tabular audit --osv` or
  `--osv-db <all.zip>` for an offline database. Only package names and
  versions are sent.
- **Secrets in the git history** that were removed from the files but stay in
  old commits, plus more token shapes (GitHub, GitLab, OpenAI, Anthropic, npm,
  SendGrid, Twilio, Azure, JWT) and high-entropy strings.
- **Dockerfile and compose rules**: root containers, `curl | sh`, unpinned base
  images, privileged containers, the Docker socket and database ports open on
  all interfaces.
- **HTML security headers and TLS**: Content-Security-Policy, framing,
  Referrer-Policy, TLS 1.0/1.1 and certificates that are untrusted or about to
  expire.
- **SARIF export** (`.sarif`) for GitHub code scanning and other tools.

### HTTP client settings, cookies and timing

- **Preferences > HTTP Client** (also Tools > HTTP Client Settings…): request
  timeout (30 s by default), connect timeout, redirect policy, an HTTP(S)
  proxy, and per-host rules to skip TLS verification or send a client
  certificate.
- **Cookies**: each collection has its own cookie jar. The new Cookies tab of a
  response lists what the server set, and Tools > Manage Cookies… shows and
  clears every jar. Turn on "Keep cookies after restart" to store them in the
  secret store.
- **Timing**: hover the time of a response to see DNS lookup, connect + TLS,
  waiting (TTFB) and download.
- Responses over 50 MB are cut at 50 MB and say so; images and PDFs keep their
  raw bytes.

### Project migrations

- **Project > Migrations** shows the project's numbered SQL migrations
  (`000001_name.up.sql` and `.down.sql`) on each connection of the project:
  pending, applied, failed halfway, changed after apply, or missing.
- **Apply Pending** and **Roll Back Last** follow the connection's Safety mode,
  and Production asks you to type the database name. Applied versions are kept
  in the table `tabular_schema_migrations` in the target database.
- Schema Compare can save its forward and rollback scripts with **Save as
  Migration…**. Project Home shows pending migrations on connected
  connections.
- `tabular migrate status|up|down` runs them from a terminal or CI
  (`status --check` fails when something is pending).

### Schema Compare

- **Database > Schema Compare…** compares two databases on tables, columns,
  primary keys, indexes, foreign keys, check constraints, views, routines and
  triggers, and replaces the old Schema Diff dialog.
- Every comparison comes with a forward script and a rollback script, in
  dependency order. The rollback warns when it cannot bring back data.
- Applying a script follows the connection's Safety mode, and asks you to type
  the database name before anything is dropped. The Compare dialog's
  "Apply to Target" now follows the Safety mode too.

### Undo and redo in diagrams

- Changes to a database diagram (moving tables, groups, relations, notes,
  layouts) can be undone with Cmd Z and redone with Cmd Shift Z, from the
  toolbar or from the new **Diagram** menu. A schema reload, a JSON import,
  linking or unlinking a database, and a merge from the database start a new
  history.
- Moving a table or group is now always saved, also when "Prevent table & group
  overlap" is off.

### Select, align and arrange diagram tables

- Select several tables: click, Cmd-click to add or remove, Shift-drag on the
  empty canvas to draw a selection rectangle, Cmd A for all. Dragging one
  selected table moves them all.
- A bar at the top of the canvas aligns the selected tables (left, centre,
  right, top, middle, bottom) or spaces them evenly, without stacking them on
  top of each other. The same commands are in the **Diagram** menu.
- **Arrange by Relations** lays tables out in layers that follow foreign keys,
  top to bottom or left to right, for the selection or the whole diagram.
  Tables from a linked database stay where they are.

### Crow's foot, hidden columns and a minimap in diagrams

- **Crow's Foot Notation** (Diagram menu, the Relations button or the canvas
  right-click menu) draws relation ends as cardinality symbols: a crow's foot
  on the many side, a bar for one and a circle for optional. The cardinality
  comes from the column metadata: a foreign key that is also the table's only
  primary key column means one to one, and a nullable foreign key means
  optional. Imported diagrams without nullability draw the relation as required. SVG export uses the same symbols, and
  hovering a relation names it, for example "many to one (optional)".
- Hide columns per table: right-click a column and choose **Hide Column**, or
  right-click a table for **Show Keys Only** (primary and foreign keys only),
  **Show All Columns** and a **Hidden** list to bring one column back. A table
  shows "+n hidden columns" at the bottom; click it to show them all. The
  Diagram menu applies Show Keys Only and Show All Columns to the selected
  tables, or to every table when nothing is selected. Relations to a hidden
  column attach to the table header. Search, text exports and DDL still see
  every column.
- A minimap in the bottom-right corner shows the whole diagram and the part
  you are looking at; click or drag in it to move there. Press M (or use
  Diagram > Minimap, or the Layout button) to show or hide it.

### Export and import diagrams

- Export a diagram as a **PNG** image, a **PDF** page or **DBML** from the
  toolbar Export menu or the Diagram menu. Large diagrams are scaled down to
  fit 8192 px, and the export runs in the background.
- **Import DBML** (dbdiagram.io) and **SQL DDL** (`CREATE TABLE`, `ALTER TABLE
  … ADD CONSTRAINT … FOREIGN KEY`, pg_dump and mysqldump files) to add tables
  and relations. The SQL is parsed, never run; unknown lines are skipped and
  counted.

### Data dictionary

- **Diagram > Data Dictionary…** saves a schema document of the open diagram
  as PDF, HTML or Markdown: tables, columns, keys, relations, notes, API
  endpoints and business processes, with a picture of the diagram in HTML and
  PDF. It opens in Tabular when it is saved.

### Design tables in the diagram

- Sketch new tables and change existing ones on the diagram canvas (**New
  Table…**, **Edit Design…**). **Diagram > Generate DDL from Design…** opens
  the SQL to apply the designs and a rollback script in SQL tabs; nothing runs
  until you run it.

### A workspace that remembers where you were

- Tabular reopens every kind of tab on startup: queries, HTTP requests, Redis
  keys, diagrams, monitors, Git graphs, comparisons, test suites, security
  audits and Project Home.
- Slow lookups (Redis previews, MongoDB samples, plugin tables, dropping a
  database) now run in the background, so the window never freezes.

### One shell for every tool

- **Activity bar**: jump between Databases, HTTP APIs, Git, Tests and more from
  the strip on the left. Tabular remembers the panel you had open.
- **Status bar**: the active connection and project, running tasks, and a bell
  for notifications. Click the project name to open Project Home.
- **Notifications**: every toast is kept in View > Notifications.
- **Command palette**: Git, HTTP and test-suite commands. Search Everywhere also
  finds repositories (`git:`), test suites (`test:`), comparisons (`cmp:`) and
  settings (`set:`).

### Git: stage part of a file

- Stage, unstage or discard a single hunk with the buttons on its header, or
  select lines (click, Shift-click, Cmd-click) and stage, unstage or discard
  just those.

### Git: interactive rebase

- Reorder, squash, fix up, reword or drop commits in a list: right-click a
  commit in Git Graph and choose Interactive Rebase from Here, or run
  Git: Interactive Rebase. No editor opens, and conflicts go to the conflict
  editor with Continue and Abort.

### Git: blame and file history

- The File Viewer shows who last changed each line (Blame) for files in a git
  repository. Click a line to open its commit.
- File History lists the commits that changed a file, across renames, with the
  diff of each revision.

### Git: readable diffs

- Diffs in the Git tab, Git Graph and Merge Review show syntax colours and
  mark the words that changed inside a line. Both can be turned off in
  Preferences > Git.
- Changed images show before and after side by side, or as an onion skin.

### Git: sign in and see progress

- Fetch, pull, push and clone ask for a password, key passphrase or SSH host
  key in a dialog when git needs one. Tabular does not save what you type.
- A progress bar shows how far a network operation is, with a cancel button;
  **Git: Cancel Network Operation** stops all of them.

### Git: create pull requests, line comments and CI status

- **Git: Create Pull Request…** creates a GitHub pull request or GitLab merge request
  from the current branch, with title and description filled from your commits, a
  draft option and **Push and create** for branches that are not pushed yet.
- Comment on any line of a Merge Review diff and reply to threads.
- The Merge Review header shows CI checks or the GitLab pipeline, refreshed while they
  run.

### Git: resolve merge conflicts in Tabular

- A conflicted file opens in a conflict editor: accept the current side, the
  incoming side, both, or edit the result, block by block. Then save, mark it
  resolved and continue the merge, rebase, cherry-pick or revert.

### Git: stashes, reflog, worktrees and submodules

- Stash all changes, only the staged ones, or selected files, and open, apply,
  pop, branch from or drop a stash in the Git sidebar.
- The History section has a Reflog view to find and restore lost commits.
- Add, open and remove worktrees, and initialize, update, sync or
  deinitialize submodules from the Branches section.

### Project Home and the trail

- **Project > Project Home** shows a project's connections, repositories, test
  suites and their last runs, the last security audit, failing data checks,
  endpoints without tests, and recent activity.
- **Table Trail**: right-click a table (or an HTTP request) to see the
  endpoints, tests and code that touch it.

### Settings and appearance

- **Match system appearance**: follow the macOS light or dark mode, with your
  choice of light theme.
- **Interface scale**: Cmd+Plus, Cmd+Minus and Cmd+0 now persist across
  restarts (View > Zoom In, Zoom Out, Actual Size).
- **Search settings**: type in the search field of Preferences, or use
  Edit > Search Settings…, to jump straight to any option.
- **Help**: the user guides now ship with the app (Help > User Guide).
