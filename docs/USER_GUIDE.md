# Tabular User Guide

Tabular is a desktop workbench for developers: a SQL and NoSQL client, an HTTP
API client, a Git client, ER diagrams, integration tests and security audits,
organised by project. Each guide below ships with the app. Open it from
**Help > Welcome**, in the **Learn** list.

## Getting around

Use the activity bar on the left to switch tools. Press Cmd+P (or Cmd+K) to
search tables, queries, requests, repositories, test suites, settings and every
menu command in one place. Help > What's New lists recent changes.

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
  test, audit, migrate).
- **Tabular as an MCP server**: let AI agents use your saved connections safely.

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
