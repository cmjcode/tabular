# Tabular User Guide

Tabular is a desktop workbench for developers: a SQL and NoSQL client, an HTTP
API client, a Git client, ER diagrams, integration tests and security audits,
organised by project. Each guide below ships with the app. Open it from
**Help > Welcome**, in the **Learn** list.

## Getting around

Use the activity bar on the left to switch tools. Press Cmd+P (or Cmd+K) to
search tables, queries, requests, repositories, test suites, settings and every
menu command in one place. Help > What's New lists recent changes.

To keep the activity bar short, right-click it and untick the tools you do not
use (Team, Security Audit, Data Health and so on); the same list is under
**Preferences > Appearance > Activity bar**. Hidden tools stay in the menu bar
and the command palette. **View > Show All Activity Bar Items** brings them
back. Databases is always shown.

**View > Performance Overlay** shows how long each UI update takes (last
frame, p50, p95, maximum over the last few seconds) against a 50 ms budget,
and how many updates went over it. Updates over the budget are also written
to the log as `[PERF] slow UI frame …` with the active tab, at most once every
10 seconds. Start Tabular with `TABULAR_PERF_OVERLAY=1` to have the overlay on
from the first frame. The overlay setting is remembered between sessions.

**Preferences > Labs** (also **Edit > Labs…**) lists the features that are new
or still changing, all off by default: Vim keybindings, inline AI completions
and the performance overlay. Each switch there is the same setting as the one
in its own menu or Preferences page.

In a database diagram, Cmd Z undoes the last change and Cmd Shift Z redoes it
(also in the **Diagram** menu). Cmd F searches the diagram, H toggles the hand
tool and L shows or hides relationship lines.

To work on several diagram tables at once, click a table to select it,
Cmd-click to add or remove one, or hold Shift and drag on an empty part of the
canvas to select every table the rectangle touches. Cmd A selects all tables
and Esc (or a click on the empty canvas) clears the selection. Dragging one
selected table moves the whole selection. With two or more tables selected, a
bar at the top of the canvas aligns them (left, centre, right, top, middle,
bottom) and, with three or more, spaces them evenly; tables that would end up
on top of each other are pushed apart. **Arrange by Relations** (Diagram menu,
the Layout button or the canvas right-click menu) lays the tables out in layers
that follow foreign keys and virtual relations, parents above (or left of)
their children; with two or more tables selected it arranges only those.
Tables from a linked database never move with any of these commands, and each
command is one undo step.

**Crow's Foot Notation** (Diagram menu, the Relations button or the canvas
right-click menu) draws relation ends as cardinality symbols instead of dots: a
crow's foot marks the many side, a bar marks one and a circle marks optional.
To keep large tables readable, right-click a column and choose **Hide Column**,
or right-click a table for **Show Keys Only**, **Show All Columns** and the
**Hidden** list. A table with hidden columns ends with "+n hidden columns";
click it to show them again. The Diagram menu applies Show Keys Only and Show
All Columns to the selected tables, or to every table when nothing is selected.
Hiding is for the picture only: search, exports and DDL keep every column. The
minimap in the bottom-right corner shows the whole diagram; click or drag in it
to move the view, and press M to show or hide it.

The diagram toolbar's **Export** menu (and the Diagram menu) saves the diagram
as a **PNG** image, a one-page **PDF** or **DBML** for dbdiagram.io, next to
JSON, SVG and Mermaid. PNG is drawn at twice the canvas size; a very large
diagram is scaled down so neither side exceeds 8192 px, and the message says
so. The PDF holds the same picture as an image on a light background, on a
page the size of the diagram. Export runs in the background, so the window
stays responsive; a file that could not be written is reported as an error.

The **Import** menu adds tables and relations from **DBML** or **SQL DDL**
files, up to 20 MB. DBML import reads tables (with `as` aliases and schema
names), columns with `pk`, `not null` and inline `ref:` settings, `Ref` lines
and blocks, and `TableGroup`; `Enum`, `Project`, `Note` and `indexes` are
skipped. SQL DDL import reads `CREATE TABLE` (columns, primary keys and
foreign keys) and `ALTER TABLE … ADD CONSTRAINT` primary and foreign keys, as
written by `pg_dump --schema-only`, `mysqldump --no-data` or SQL Server
scripts with `GO`; the SQL dialect follows the diagram's connection. The SQL
is only read, never run. Statements and lines that are not understood are
skipped and listed in the log; the message counts them. New tables are placed
beside the diagram, existing tables keep their place, and an import is one
undo step.

**Data dictionary** (Export menu, Diagram > Data Dictionary… or Project > Data
Dictionary…) writes a schema document of the open diagram: a summary, every
table with its comment, groups, all columns (type, key, nullability and what
they reference, including columns hidden on the canvas), references in both
directions, API endpoints and notes, then the relation list and the business
processes. The file extension picks the format: **PDF**, **HTML** (one
self-contained page with a table of contents) or **Markdown**. HTML and PDF
include a picture of the diagram. Tables from linked databases are left out;
from a subset tab only the tables shown are included, and the document says
so. The document holds the connection name and database name, never the host,
user or password. The PDF uses the standard PDF fonts, which cover Latin text
only: other characters print as `?` and the summary says so; use HTML or
Markdown for such schemas. The file opens in Tabular when it is saved.

**Designing tables.** Right-click the canvas and choose **New Table…**, or use
the toolbar **Design** menu, to sketch a table: name, columns (type, nullable,
primary key) and foreign keys to other tables. **Edit Design…** on a table's
context menu changes an existing table the same way. A design is kept beside
the live columns, so reloading the schema never overwrites it; the table header
shows **New** or **Design** with the number of added, changed and removed
columns. **Generate DDL…** (Design menu or Diagram > Generate DDL from
Design…) opens two SQL tabs on the diagram's connection: the script that
applies the designs and a rollback script. Nothing is run until you run the
script yourself, and the header lists any column the script drops. Once the
database matches a design, the design is cleared on the next schema reload.
**Discard Design…** drops one design, **Discard All Designs** drops them all
(both can be undone). Tables from linked databases cannot be designed.

### Appearance and Liquid Glass

**Preferences > Appearance** chooses the theme (Dark, Light, Light Soft) and
whether it follows the system. **Liquid Glass** (on by default, also in
**View > Liquid Glass**) gives controls a rounded glass shape. On macOS it also
makes the sidebar, activity bar, menu bar and status bar translucent, so the
desktop shows through them blurred; editors, result grids and diagrams stay
solid. With **Reduce transparency** on in System Settings > Accessibility >
Display, Tabular keeps the glass shapes and draws solid surfaces.

### Custom themes

A custom theme is a JSON file in the `themes` folder of the Tabular data
directory. **View > Open Themes Folder** (or **Open Themes Folder** under
**Preferences > Appearance > Custom theme**) creates the folder with an example,
`nord-example.json`, and opens it. Pick a theme in **Preferences > Appearance >
Custom theme**; choose **None (built-in theme)** to go back.

```json
{
  "name": "Nord",
  "base": "dark",
  "accent": "#88C0D0",
  "background": "#2E3440",
  "panel": "#3B4252",
  "text": "#ECEFF4",
  "muted_text": "#A3ABB9",
  "border": "#4C566A",
  "selection": "#5E81AC",
  "widget": "#434C5E",
  "widget_hover": "#4C566A"
}
```

`base` (`dark`, the default, or `light`) decides the starting palette. Every
colour is optional and written as `#RRGGBB` or `#RRGGBBAA`: `background` fills
the content area, `panel` the sidebar, activity bar, tab bar and menus, and
`widget`/`widget_hover` the buttons and inputs. Unknown fields are an error,
so a typo does not pass silently. After editing a file, use **View > Reload
Custom Theme**. A file that does not parse is shown greyed out in the list with
the error on hover, and Tabular keeps the built-in theme. Editor syntax colours
follow the editor theme, not the custom theme.

## Running SQL queries

### Results in their own window

**View > Open Result in New Window** (or right-click a result tab > **Open in
New Window**) opens the current result as a snapshot in a separate window that
you can move to another screen, for example to compare it with the result of
an edited query. The snapshot does not change when the query runs again or the
tab closes. It has a row filter, **Copy as TSV**, and Copy Value / Copy Row on
right-click. A snapshot keeps at most 100,000 rows. These windows are not
restored with the session.

**View > Move Tab to New Window** (or **Move to New Window** in a tab's
right-click menu) shows an HTTP request, diagram, Git, compare, test, audit,
migrations, mock server or file tab in its own window, live, so you can keep
it on another screen while you work in the main window. The tab stays in the
tab bar; selecting it in the main window offers **Bring Back** and **Show
Window**. Closing the window, or opening the tab to the side, brings it back.
Query tabs stay in the main window (use **Open Result in New Window** for
their results). Tab windows are not restored with the session.

### Vim mode

Turn it on with **Edit > Vim Mode** (or **Preferences > Editor > Vim mode**,
or **Preferences > Labs**). The status bar shows `NORMAL`, `INSERT`, `VISUAL`
or `VISUAL LINE`, plus a pending register, count or operator such as
`NORMAL "a2d`; click it to turn Vim mode off.

| Keys | Action |
|---|---|
| `h j k l`, `w b e`, `0 ^ $`, `gg`, `G`, `5G` | Move (counts work: `3j`, `2w`) |
| `i a I A o O` | Insert before / after / line start / line end / new line below / above |
| `Esc` | Back to normal mode (also closes the completion popup) |
| `x X`, `D`, `dd`, `d` + motion (`dw`, `de`, `d$`, `dj`, `dk`, `dG`, `dgg`) | Delete |
| `C`, `cc`, `c` + motion (`cw`, `c$`) | Change (delete, then insert) |
| `yy`, `Y`, `y` + motion, `p`, `P` | Yank and paste (line-wise or character-wise) |
| `r` + char, `J` | Replace one character, join the next line |
| `iw aw`, `i" a"`, `i' a'`, `` i` a` ``, `i( a(` (`ib`), `i[ a[`, `i{ a{` (`iB`), `i< a<` | Text objects after `d`, `c`, `y` or in visual mode: `ci(` changes the arguments of a call, `di'` empties a string, `d2i(` reaches the next pair out |
| `v`, `V` | Visual mode (character-wise, line-wise). Motions and text objects extend the selection; `o` swaps its ends |
| In visual mode: `d x`, `c s`, `y`, `p`, `u U ~`, `r` + char, `J` | Delete, change, yank, replace with the register, lower / upper / toggle case, replace every character, join lines. `D X C S Y` act on whole lines |
| `"a`–`"z` before a command | Use a named register (`"ayy`, `"ap`); `"A`–`"Z` append to it |
| `"0`, `"_`, `"+` / `"*` | Last yank, discard (`"_dd` keeps the register), system clipboard |
| `.` | Repeat the last change made in normal mode, with what you typed in insert mode (`cw` + new name, then `w.`). A count repeats it that many times |
| `u`, Ctrl-R | Undo, redo (on Windows and Linux redo is Ctrl+Y, since Ctrl+R is Refresh) |

Cmd/Ctrl shortcuts, arrow keys and function keys keep working in normal mode.
Clicking or Shift-selecting with the mouse ends visual mode. Changes made from
visual mode are not repeated by `.`, and text typed in insert mode is only
repeated when it was typed in one go (no arrow keys or clicks in between).
Macros, marks, search (`/`, `n`) and `:` commands are not supported.

**Folding.** Hover the line-number gutter to see a chevron next to every
region that can fold: a statement over several lines, a `BEGIN … END`,
`CASE … END` or `IF … END IF` block, parentheses spanning three lines or more,
a `/* … */` comment and three or more `--` comment lines in a row. Click the
chevron to fold; the first line stays visible with a badge that unfolds it on
click. Moving the cursor into a folded region opens it. Folding only hides
lines: running, copying, saving and formatting still use the whole text, so
running a folded statement runs all of it. Edit > Fold / Unfold at Cursor
(Cmd Alt [), Fold All (Cmd Alt Shift [) and Unfold All (Cmd Alt Shift ]).

**Bookmarks.** Click the gutter left of the line numbers, or use Edit > Toggle
Bookmark (Cmd Alt K), to bookmark a line. Next Bookmark (Cmd Alt .) and
Previous Bookmark (Cmd Alt ,) wrap around; Edit > Go to Bookmark… lists them.
Bookmarks move with the text when you add or remove lines above them, and a
bookmark on a deleted line goes away. Folds and bookmarks are saved with the
tab and come back after a restart. On Windows and Linux, Cmd is Ctrl.

**Ways to run.** The Run button runs the selection, or the statement at the
cursor when nothing is selected (Cmd Enter). Right-click it, or use the Database
menu, for **Run Statement at Cursor** (ignores the selection), **Run All** (every
statement in the editor) and **Run Without Row Limit**, which keeps up to
1,000,000 rows for that run instead of the limit in Preferences. While a query
runs, the Run button turns into a red Stop button.

**Result tabs.** A script with several statements gives one result tab per
statement. A comment on the first line of a statement names its tab:

```sql
-- Orders per month
SELECT date_trunc('month', created_at), count(*) FROM orders GROUP BY 1;
```

Hover a tab for its row count, time and SQL. The cross closes a tab (a
middle-click does too); **Close Others** keeps only the one you clicked.

**Pin a result.** Click the pin at the left of the bar under the grid, use
**Database > Pin Result**, or right-click a result tab and choose **Pin**. A
pinned result stays when you run another query: the new result opens in its own
tab next to it, so you can compare two queries, or the same query before and
after a change. Click the pin again to unpin; an unpinned result is replaced by
the next run as usual.

- The result tabs appear above the grid as soon as there is more than one tab,
  or one pinned result.
- A result that is loaded page by page from the server (a `SELECT` without
  `LIMIT`, or a table opened from the sidebar) keeps paging while it is pinned.
  When the next query runs, or the table is refreshed, the page that is showing
  is kept as the pinned result.
- A pinned result is a read-only snapshot held in memory: at most 100,000 rows
  each and 20 pinned results per tab. Pins are not restored when you restart
  Tabular.

**Files changed on disk.** When a `.sql` file open in a tab changes outside
Tabular (a `git pull`, another editor), the tab reloads it within a few seconds,
or as soon as you come back to the window. If the tab has unsaved changes, a bar
above the editor asks whether to **Reload** the file or **Keep Mine**; keeping
yours means the next save overwrites the file.

**Stop and Cancel.** The first 500 rows of a long result show while the rest is
still loading. While a query runs, **Stop** (the button next to the running
query, Query > Stop Fetching, or Cmd Shift .) stops reading rows and keeps the
rows already loaded; the status says how many rows you got and that more were
available. **Cancel** throws the result away. Both cancel the statement on the
server, so Stop on a running INSERT, UPDATE or DELETE cancels it the same way
Cancel does.

**Parameters.** A query with `:name`, `$1` or `?` placeholders opens the
parameter dialog. On PostgreSQL, MySQL, SQLite and SQL Server the values are
sent to the server as bound parameters, separately from the SQL text, so a
value such as `a' or '1'='1` is only ever a value. Auto sends `NULL` and numbers
as typed values and everything else as text; choose **SQL expression** to
insert a value as SQL (for example `now() - interval '1 day'`). On PostgreSQL a
text value is sent as `text`: compare it with a date, timestamp or boolean
column by casting the placeholder (`:since::date`) or by using SQL expression.
On PostgreSQL `?` is the JSON operator, not a parameter. Query history keeps the
query with its `:name` placeholders and a `-- params: :name` line, never the
values. In manual-commit tabs, SQL Server scripts with `GO` and other engines,
the values are inserted as escaped SQL literals instead.

**Environment variables.** `{{KEY}}` in a query is replaced with the value from
the active environment of the project that owns the connection, before the
Safety mode looks at the query, so a confirmation names the real table. A
variable the environment does not have, or a secret variable, stops the query
with a message instead of sending `{{KEY}}` to the server, and the editor marks
it as you type (SQL2011). History keeps the text with `{{KEY}}`. The status bar
shows the environment of the tab's project; click it to switch.

**Grid edits in manual-commit tabs.** With **Manual commit** on, saving grid
changes writes them inside the tab's open transaction (a transaction is opened
if none is). Each save is wrapped in a savepoint: if a statement fails or
changes a different number of rows than expected, only that save is undone and
the transaction stays as it was. The toolbar shows how many grid changes are
waiting; nothing is committed until you press Commit, and Rollback undoes them.
Grid saves also follow the connection's Safety mode: Read-only refuses them and
"Confirm all writes" always shows the review first.

## MongoDB queries

Open a collection from the sidebar, or choose **Database > New MongoDB Query**,
to get a tab on that MongoDB database. A command is a JSON document; Run (Cmd
Enter) sends the JSON object under the cursor, or the selection. A selection
with several objects (separated by spaces, `;` or `,`) runs them one by one,
and the Safety mode checks each of them. Extended JSON
works everywhere, for example `{"_id": {"$oid": "..."}}`,
`{"$numberLong": "5"}` or `{"$date": "2026-01-01T00:00:00Z"}`.

| Command | Example |
|---|---|
| find (default) | `{"collection": "orders", "filter": {"status": "open"}, "projection": {"total": 1}, "sort": {"created": -1}, "skip": 0, "limit": 50}` |
| aggregate (when `pipeline` is set) | `{"collection": "orders", "pipeline": [{"$group": {"_id": "$status", "n": {"$sum": 1}}}]}` |
| count | `{"op": "count", "collection": "orders", "filter": {"status": "open"}}` |
| distinct | `{"op": "distinct", "collection": "orders", "key": "status", "filter": {}}` |
| insertOne | `{"op": "insertOne", "collection": "orders", "document": {"total": 10}}` |
| insertMany | `{"op": "insertMany", "collection": "orders", "documents": [{"total": 1}, {"total": 2}]}` |
| updateOne / updateMany | `{"op": "updateOne", "collection": "orders", "filter": {"_id": 7}, "update": {"$set": {"total": 12}}, "upsert": false}` |
| replaceOne | `{"op": "replaceOne", "collection": "orders", "filter": {"_id": 7}, "replacement": {"total": 12}}` |
| deleteOne / deleteMany | `{"op": "deleteMany", "collection": "orders", "filter": {"status": "old"}}` |

- Results show as a grid: nested fields become columns such as `customer.name`,
  arrays and other values show as JSON. A find without `limit` stops at
  **Max rows per result** (Settings > Performance) and says the result was
  truncated. Stop cancels a running query. An aggregate that ends in `$out` or
  `$merge` writes its output collection and shows a one-line result.
- `update` needs operators such as `$set` (or a pipeline array);
  `replacement` must be a whole document without operators. Update, replace
  and delete need a `filter`; write `{}` to match every document.
- **Safety mode** applies as for SQL: find, aggregate, count and distinct are
  reads, so a Read-only connection runs them; inserts, updates, replaces,
  deletes and an aggregate with `$out` or `$merge` (also inside `$facet`,
  `$lookup` or `$unionWith`) are writes. An update, replace or delete with an
  empty filter `{}` asks first on every mode except Read-only, which blocks it.
- **Document editor**: in the result of a find, right-click a cell for **Edit
  Document…**, **Duplicate Document…** or **Delete Document…**, and the grid
  background for **Insert Document…**. Edit loads the whole document by its
  `_id` (also when `_id` is a string, number or UUID) and shows it as Extended
  JSON. **Canonical** keeps every type; **Relaxed** is easier to read, and
  switching modes without editing keeps the loaded types, but edits made in
  Relaxed save small `NumberLong` values as Int32. Changing `_id` is not
  allowed; duplicate the document instead. The row is found by its `_id`
  cells, so the grid needs the `_id` column; when two documents show the same
  `_id` text (for example the string "5" and the number 5) the editor refuses
  instead of guessing. Every save and delete passes the Safety mode, and the
  find runs again afterwards. Aggregate results, and tabs with several
  results, cannot be edited.

## Redis

Opening a Redis connection opens the **Redis browser**: keys on the left,
the selected key on the right. The query editor on a Redis connection runs
any Redis command.

- **Editor commands** follow `redis-cli` quoting: a value with spaces goes in
  double or single quotes, for example `SET greeting "hello world"` or
  `HSET user:1 name 'Ann O''Brien'`. Inside double quotes `\"`, `\\`, `\n`,
  `\t` and `\xHH` are escapes; inside single quotes only `''` is. Each line is
  one command; several lines run in order and the last result is shown.
  Lines starting with `#`, `//` or `--` are skipped. `KEYS pattern` runs as an
  incremental `SCAN`, so it never blocks the server. Subscriptions
  (`SUBSCRIBE`, `PSUBSCRIBE`, `MONITOR`) and blocking commands with timeout 0
  (`BLPOP q 0`, `XREAD BLOCK 0 …`) are refused; use the Pub/Sub Monitor or a
  timeout.
- **Safety mode** applies to every command, typed or from the browser: reads
  run on a Read-only connection, writes are confirmed or blocked, and
  `FLUSHDB`/`FLUSHALL` always ask first.
- **Values are shown page by page** (200 elements): lists by index, hashes
  and sets through `HSCAN`/`SSCAN`, sorted sets with scores, and streams by
  entry ID with their fields. **Load more** fetches the next page; large
  collections are never read whole. Strings show their first 64 KiB.
- **Editing**: edit a string value in place, or a row of a hash, list, set or
  sorted set (pencil to edit, trash to remove, the row at the bottom to add).
  Renaming a hash field or a set member adds the new one first, then removes
  the old one. Removing a list row removes the first element with that value.
  Streams take new entries (`XADD`) and entry deletes (`XDEL`).
- **TTL, rename and delete**: set a TTL in seconds (**Apply**) or remove it
  (**Persist**). **Rename…** never overwrites another key: when the new name
  exists, Tabular says so and nothing changes. **Delete…** always asks first.
  On a Read-only connection every edit control is disabled.
- **Pub/Sub Monitor** (**Database > Redis Pub/Sub Monitor**, or **Pub/Sub** in
  the browser): subscribe to channels or patterns (`news.*`), click a chip to
  unsubscribe, pause the view, filter, and click a message to see its full
  payload (JSON is formatted). The last 2000 messages are kept and payloads
  over 64 KiB are cut. **Publish** sends a message through the Safety mode.
  When the connection drops the tab says **Disconnected** and offers
  **Reconnect**; closing the tab ends the subscription.

## Users and sessions

**Database > Users and Privileges** lists the users, roles and grants of the selected
connection. On SQL Server it shows logins and database users with their type
instead of a host; Create User asks for the principal type (SQL login, Windows
login or contained user) and the database. Server roles and database roles are
listed separately. Every change passes the connection's Safety mode, so a
Read-only connection refuses it and "Confirm all writes" asks first.

**Database > Lock Tree** shows which session blocks which, on PostgreSQL, MySQL,
MariaDB and SQL Server. Select a session and click **Locks** to see the locks it
holds or waits for. Your own monitoring session is marked and cannot be killed.

## Guides

- **Projects**: group connections, repositories, HTTP folders and tests into a
  project, switch between environments, and apply the project's numbered SQL
  migrations.
- **Project Home and the trail**: the overview tab for a project, and the trail
  from a table or endpoint to its tests and code.
- **Error checking in the query editor**: live diagnostics, the Problems list,
  quick fixes and what every diagnostic code means.
- **HTTP API folders linked to a code repository**: requests, environments,
  integration test suites and Quick Test from a repository.
- **Git client**: status, commits, branches, the Git Graph and Merge Review.
- **Import, export and transfer**: file formats, encrypted exports, table
  transfer, data compare, schema compare (forward and rollback scripts) and
  multi-source comparison.
- **Security Audit**: read-only checks of a project's databases, REST API and
  source code, with reports in PDF, Markdown and HTML.
- **Set up from a Git folder**: create a project, connections and HTTP folders
  from a repository.
- **File Viewer**: images, PDF, Markdown, CSV and source files in a tab.
- **Harness History**: frequent queries grouped and documented by AI.
- **Native Database Backup & Restore Wizard**: backups with the database's own
  tools.
- **DBA Process Monitoring, User Management & Enterprise Security**: process
  lists, users and roles.
- **Platform integration**: the `tabular` command line (query, schema, export,
  test, audit, migrate, mock, docs).
- **Tabular as an MCP server**: let AI agents use your saved connections safely.

## Mock Server

Tools > Mock Server (or "HTTP: Mock Server" in the command palette, or a
collection's context menu in the APIs sidebar) serves an API collection on
`http://127.0.0.1:4010` from the examples saved on its requests. Save an
example with the save button in the response bar of a saved request; OpenAPI
imports bring the spec's examples. Press **Start** to serve, and watch each
request in the log. The server only listens on this computer unless you tick
**Allow other devices on the network**, and it stops when you close the tab or
quit. See [HTTP API: Mock server](HTTP_API_REPOSITORY.md#mock-server).

## API Documentation

Project > API Documentation… (or "Project: API Documentation" in the command
palette, or **Generate Documentation…** in a collection's context menu in the
APIs sidebar) turns a project's API collection, saved example responses and
business flows into documentation. Pick the collection and an environment, then
**Preview** it as Markdown or **Export…** it as HTML, Markdown, PDF or JSON.
Tokens, passwords, cookies and secret variables are never included. From a
terminal: `tabular docs <project> --out api.html`. See
[HTTP API: API documentation](HTTP_API_REPOSITORY.md#api-documentation).

## Dev Toolbox

Tools > Dev Toolbox (or "Tools: Dev Toolbox" in the command palette) opens a tab
with offline helpers. Pick a tool in the list on the left:

- **JWT**: paste a token (a leading `Bearer` is fine) to see the header,
  payload and the `exp`, `iat` and `nbf` times. Enter the HMAC secret to check
  an HS256, HS384 or HS512 signature. RS, ES and PS signatures are not checked.
- **Base64** and **URL Encode**: encode or decode. Base64 decoding accepts
  line breaks, missing padding and the URL-safe alphabet; bytes that are not
  text are shown as hex.
- **Hash**: MD5, SHA-1, SHA-256, SHA-384 and SHA-512 of the input, or HMAC when
  you enter a key.
- **UUID**: generate v4 or v7 UUIDs, or paste one to see its version, variant
  and, for time-based UUIDs, when it was made.
- **Timestamp**: a Unix time in seconds, milliseconds, microseconds or
  nanoseconds (told apart by the number of digits), or a date, shown in UTC,
  local time and relative to now.
- **Regex**: matches are highlighted in the sample text and listed with their
  groups; enter a replacement to preview a replace-all (results over 4 MB
  are refused).
- **JSON / YAML**: convert either way; numbers, booleans and null keep their
  types. JSON has no infinity or NaN, so YAML `.inf` and `.nan` are reported
  as errors, and a YAML number too large for a double stays text; integers beyond 64 bits are read
  as decimals and lose precision. Documents whose aliases expand past one
  million values are refused.
- **Cron**: five fields (minute hour day month weekday) or `@daily`-style
  macros, explained in words with the next five runs in local time.

Nothing leaves your machine, and the tab never saves what you paste: after a
restart it reopens on the same tool with empty fields.

## Generate Test Data

Database > Generate Test Data… (also Project > Test Data…, "Database: Generate
Test Data" in the command palette, or right-click a table in the sidebar >
Generate Test Data…) opens a window for the connection and database of the
active tab, or for the table you clicked.

1. Tick the tables to fill and set a row count for each (up to 100 000 per
   table). Tables that reference each other are filled parents first.
2. Choose a seed or keep the random one. The same seed on the same data gives
   the same rows; a new seed is picked after each successful run.
3. Click **Preview SQL**. Tabular reads the table structure (nullability,
   primary and unique keys, identity columns, defaults, enum values, foreign
   keys) and the keys that already exist, then shows the first 20 statements.
   After the first preview, **Column generators** lets you pick another
   generator per column, such as Email, Full name, City, Date, UUID, NULL or
   the database default.
4. Click **Insert Rows**. All statements run in one transaction; the progress
   bar counts statements and **Cancel** rolls everything back. If any
   statement fails, nothing is kept.

How values are chosen:

- Integer primary keys and unique integers continue after the current
  maximum, so they never collide with existing rows. Unique text gets a short
  run-specific suffix; UUID columns get new UUIDs.
- Foreign keys point at rows generated in the same run or at rows that
  already exist in the parent table (up to 1000 sampled keys). If a required
  parent table is empty and not ticked, the preview tells you to add it.
- A nullable self-reference (`employees.manager_id`) and nullable foreign keys
  in a loop of tables are set by a second pass of `UPDATE` statements. A loop
  in which every foreign key is NOT NULL cannot be filled and is refused
  before anything runs.
- Generated and computed columns are skipped. Columns of unknown types are
  set to NULL when nullable, otherwise to their default.
- Emails and URLs use the reserved `example.com`, `example.org` and
  `example.net` domains, and phone numbers the fictional +1-555 range.

Generate Test Data is refused on connections whose environment is Production
and on connections in Read-only Safety mode; with Confirm all writes you
confirm the statements first. It is not available to MCP agents.

## Environments Matrix

Project > Environments Matrix (or "Project: Environments Matrix" in the command
palette) opens one tab per project. Rows are variable keys; columns are the
project's environments (the ones SQL, the REST client and tests use) and every
`.env` file found in the project's repositories, for example
`api/.env.production` or `deploy/staging/.env`. Template files such as
`.env.example` form an extra column with the keys that are expected.

- Keys are matched without regard to case, and an `export ` prefix is ignored.
- A key that looks like a secret (`PASSWORD`, `TOKEN`, `SECRET`, `API_KEY`,
  a URL with a password, ...) shows a lock instead of its value. Click the eye
  to reveal one value; it is hidden again after 30 seconds. Values that differ
  between two sources of the same environment are marked "differs"; the
  comparison uses fingerprints, not the values.
- Findings at the bottom list keys missing in an environment, empty values,
  a secret that has the same value in Production and another environment,
  and secret values in `.env` files that git tracks (even if `.gitignore`
  lists them later). Click a finding to show only that key.
- Right-click a cell to copy the key to another project environment, add a
  value from a `.env` file to a project environment, or Mark as secret, which
  moves a plain value to the keychain. Secrets are always stored in the
  keychain, never in the project file; if the keychain cannot store one,
  nothing changes and an error is shown. `.env` files in repositories are
  only read, never written.

## Log viewer

File > Open Log File… (or "Logs: Open Log File..." in the command palette)
follows a log file in a tab named "Logs: <file>". The Open as Log button in the
File Viewer does the same for the file you are looking at.

- When the file opens, only its last 10 MB is read. Load earlier reads the
  previous 2 MB each time. At most 200,000 lines are kept; the oldest are
  dropped first and the status bar says how many.
- New lines are read twice a second. When the file is rotated (renamed and
  created again) or truncated, the tab keeps following it and adds a note
  line; nothing is shown twice. A file that does not exist yet is opened as
  soon as it appears.
- The level buttons show or hide ERROR, WARN, INFO, DEBUG and TRACE lines.
  Shift+click shows only that level. Lines without a level of their own, such
  as stack-trace lines, belong to the line above them and follow its level.
- Type in the filter box to keep matching lines (case-insensitive unless Match
  case is on; regular expressions with the regex button). Filtering runs in
  the background, so typing stays fast on big logs.
- Follow keeps the newest line in view. Pause freezes the view; new lines keep
  arriving and the status bar counts them until you resume. Clear empties the
  tab, Wrap wraps long lines.
- Locations in stack traces, such as `src/orders/service.rs:120`,
  `at com.shop.Order(Order.java:42)` or `File "app.py", line 7`, become
  links when a file with that path exists in one of the active project's
  repositories or in the repository that holds the log. Paths from another
  machine (`/home/ci/build/src/...`) are matched by their longest common
  ending. Click a link to open the file at that line; right-click a line to
  copy it.
- Colour codes in the log are removed. Closing the tab stops following the
  file.

## Terminal

View > Toggle Terminal (Ctrl+Backtick, Cmd+Backtick on macOS, or the terminal
button in the status bar) shows a terminal panel under the editor. Tools > New
Terminal opens another session, and Tools > New SSH Session… opens one on another
machine.

- A new terminal starts your login shell in the first cloned repository of the
  active project. A project without a cloned repository starts in your home
  folder, shown as "~" in the session title.
- Each project keeps its own sessions. Switching projects shows that project's
  terminals; the others keep running in the background.
- The shell sees `TABULAR_DATA_DIR` and has the app's folder first in `PATH`,
  so `tabular test`, `tabular query` and `tabular migrate` use the same data as
  the app.
  If your shell profile sets `TABULAR_DATA_DIR` itself, that value wins.
- While the terminal has focus, every key goes to the shell, including Esc,
  Ctrl+C, Ctrl+W and Ctrl+R. On Windows and Linux only Quick Open (Ctrl+P) and
  Toggle Terminal stay global; on macOS, Cmd shortcuts keep working.
- Drag to select text, double-click to select a word, and copy with Cmd+C
  (Ctrl+C with a selection on Windows and Linux; the selection is then cleared,
  so the next Ctrl+C interrupts) or the right-click menu,
  which also has Paste and Clear. Multi-line pastes are sent as one paste, not
  run line by line, when the shell supports bracketed paste.
- Scroll with the mouse wheel to read the last 5000 lines; typing jumps back to
  the prompt.
- When the shell exits, the panel shows its exit code and a Restart button.
  Kill terminal (the bin icon) ends a session. Quitting Tabular ends every
  shell it started.

The panel height is remembered; sessions are not restored after a restart.

### SSH sessions

**Tools > New SSH Session…** opens a saved SSH profile (see "SSH and credential
profiles") in the terminal panel. It needs no `ssh` program, so it also works in the
iPad, iPhone and Android apps, where it is the only kind of terminal.

- The first connection to a host shows its key fingerprint. Compare it with the
  server's before you choose **Trust and connect**. If the key changes later, Tabular
  refuses to connect; when the server really was replaced, use **Forget Host Key** in
  the profile.
- On iPhone and iPad, add the private key in the profile with **Choose File…** or
  **Paste**; it is kept in the Keychain. If the profile has no passphrase for an
  encrypted key, Tabular asks for it and does not save your answer.
- When the connection drops, **Reconnect** starts the session again. Run `tmux` on the
  host to keep programs running meanwhile.
- On touch devices a bar above the keyboard has Esc, Tab, Ctrl, the arrows and Paste.

Jump hosts, two-factor sign-in and ssh-agent keys are not supported in these sessions.

## Importing connections

**Database > Import Connections from DBeaver…, from DataGrip… or from TablePlus…**
reads the other app's connection list and adds the connections you do not have
yet:

| App | File to pick |
|---|---|
| DBeaver | `data-sources.json` (in the DBeaver workspace, `General/.dbeaver/`) |
| DataGrip | `dataSources.xml` in a project's `.idea` folder. `dataSources.local.xml` next to it (user names) and `options/sshConfigs.xml` in the IDE settings folder (SSH tunnels) are read too when they are there |
| TablePlus | `Connections.plist` in `~/Library/Application Support/com.tinyapp.TablePlus/Data/`; group names come from `ConnectionGroups.plist` next to it |

PostgreSQL (also Redshift and CockroachDB), MySQL and MariaDB, SQLite, SQL
Server, MongoDB and Redis connections are imported; other drivers are listed as
skipped with the reason. A connection that points at the same server, port,
database and user as one you already have is skipped ("Skipped (already
exists)"), so importing twice does not create duplicates. Imported connections go
to the folder **Imported from <app>**, with the app's group or folder as a
sub-folder.

**Passwords are never imported.** These apps keep them in the system keychain;
enter each password when you first connect. A TablePlus file saved as a binary
plist can only be read on macOS; on Windows and Linux export the connections as
XML first.

## SSH and credential profiles

**Database > SSH & Credential Profiles…** keeps settings that many connections
share:

- An **SSH profile** holds a bastion host, port, user, key path or password,
  jump host and the unknown-host-key setting.
- A **credential profile** holds a database user name and password.

In the connection form, pick an SSH profile under **SSH Tunnel** or a credential
profile next to **Credentials**. The fields then show the profile's values and are
read-only. Change the profile once and every connection that uses it picks up the
new values; their open connections are closed so the next query reconnects with
the new key or password. Profile passwords live in the secret store, never in the
connections database or a file.

**Password from a command.** Instead of a saved password, a credential profile
can run a command that prints the password: a 1Password reference
(`op read op://Private/db/password`), a Vault secret
(`vault kv get -field=password secret/db`), or an AWS RDS IAM token
(`aws rds generate-db-auth-token --hostname HOST --port 5432 --username USER`).
The command runs when a connection opens, not when the connection list loads, and
its output is kept in memory for 10 minutes; it is never written to disk or to the
log. If connecting fails, the next attempt runs the command again. Tools installed
with Homebrew are found even when Tabular is started from the Dock.

**Tunnel from a command.** For a database behind Kubernetes, AWS SSM, Cloudflare
Access or the Cloud SQL proxy, put a **Tunnel command** in the connection form
instead of an SSH tunnel. Write `{port}` where the local port goes:

```text
kubectl port-forward -n db svc/postgres {port}:5432
aws ssm start-session --target i-0abc --document-name AWS-StartPortForwardingSessionToRemoteHost --parameters host=db.internal,portNumber=5432,localPortNumber={port}
cloudflared access tcp --hostname db.example.com --url 127.0.0.1:{port}
cloud-sql-proxy --port {port} project:region:instance
```

Tabular picks a free local port, runs the command, waits up to 30 seconds for the
port to open and connects to `127.0.0.1` on it. The process is reused while it
runs and stops when you edit or disconnect the connection or quit Tabular. If the
command exits first, the error shows the end of its output.

A profile that is still used cannot be deleted; the message lists the connections
that use it. If a profile's password cannot be read (for example the secret store
is locked), connecting fails with "SSH profile '<name>' password unavailable"
instead of trying an empty password.

When an import brings SSH tunnels, Tabular links each one to an SSH profile with
the same host, port and user, or creates one profile per bastion (named
`<user>@<host>`), so ten connections behind one bastion share one profile.

On iPhone and iPad, choose the private key with **Choose File…** or **Paste**
instead of typing a path; see "Not available on iPhone and iPad" in
`PLATFORM_INTEGRATION.md` for what else differs there.

## SSH File Browser

Right-click a connection that has SSH settings and choose **Browse Files over
SSH** (or Tools > Browse Files over SSH… for the active connection). The Files
window uses the connection's SSH host, port, user, key or password, jump host
and host-key setting, exactly like its SSH tunnel; it needs `sftp` on your
computer, and `sshpass` for password sign-in.

- The window starts in your home folder. Use the up and home buttons, the
  breadcrumbs, or type an absolute path (`~` means home) and press Enter.
- Double-click a folder to open it, or a file to open a copy in the File
  Viewer. Right-click a file for **Download…**, **Rename…** and **Delete…**
  (Delete removes files and empty folders).
- Upload with the upload button or by dropping files on the window. Uploads,
  renames and deletes always ask first; on a Production connection the window
  shows a red banner.
- After you save an opened file (Cmd+S), Tabular asks **Upload changes?**. The
  upload is refused when the file's size or modification time on the server
  changed since you opened it; open it again to get the new version. Copies are
  kept in `sftp_cache` in the Tabular data folder.
- **Open SSH Terminal** (terminal button) starts an `ssh` session to the same
  host in the terminal panel; Restart reconnects.

Passwords are passed to `sshpass` through its environment only, never on the
command line or in logs. The SSH file browser is not available in the mobile
apps.

## Git: stashes, reflog, worktrees and submodules

- **Stash**: Tools > Git: Stash Changes… (or right-click a file or section in
  the Git sidebar) stashes all changes, only staged changes (git 2.35 or newer)
  or chosen files. The Stashes list under the changes opens, applies, pops,
  turns into a branch or drops a stash; dropping asks first.
- **Reflog**: Tools > Git: Show Reflog, or the Reflog switch in History, lists
  where HEAD has been. Right-click an entry to branch, check it out or reset
  the current branch to it (a hard reset asks first).
- **Worktrees**: Tools > Git: Add Worktree… checks out a branch in a second
  folder. The Branches section lists worktrees; removing one asks first.
- **Submodules**: Tools > Git: Update Submodules initializes and updates all of
  them. The Branches section lists each submodule with its state;
  Deinitialize asks first.

See `docs/GIT_CLIENT.md` for details.
