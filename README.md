<div align="center">

# Tabular

Your fast, native, cross‑platform SQL & NoSQL database client (Desktop, with early builds for iPhone and iPad) — built in Rust, and built for the AI era: a safe door between your coding agents and your databases.

![ER diagram with API endpoints generated from the Git repository, linked to the tables they touch](screenshots/api-diagram-links.jpg)

</div>

## Why Tabular in the AI era

Coding agents already write a large share of your SQL. What they lack is a safe way to see the
real database. Tabular is that door: Claude Code, Cursor, Codex and any other
[MCP](https://modelcontextprotocol.io) client can inspect schemas and run queries through
Tabular, while the passwords, the SSH tunnels and the final say on writes stay with you.

```mermaid
flowchart LR
    subgraph Agents["Your AI agents"]
        A1["Claude Code"]
        A2["Cursor"]
        A3["Codex / Gemini CLI"]
        A4["Any MCP client"]
    end

    subgraph Tabular["Tabular  ·  tabular mcp"]
        direction TB
        T1["Schema and read-only queries: instant"]
        T2["Writes wait for your approval"]
        T3["Every call is logged"]
        T4["Credentials never leave here"]
    end

    subgraph DBs["Your databases"]
        D1[("PostgreSQL")]
        D2[("MySQL / MariaDB")]
        D3[("SQLite · SQL Server")]
        D4[("MongoDB · Redis")]
    end

    Agents -- "MCP, no passwords" --> Tabular
    Tabular -- "your credentials, SSH, mTLS" --> DBs
```

**What you get**

- **You stay in control.** Every connection has an agent access level: `Read only` (the
  default), `Ask`, `Edit` or `Agent`. Risky statements are queued and run only after you
  approve them in the Tabular window.
- **Agents get real context, not guesses.** 29 MCP tools cover live schema and DDL, sample
  rows, `EXPLAIN` plans, running queries, ER diagrams, query history, notes and per-project
  memory. No more pasting a stale schema dump into a chat.
- **Your model, your machine.** The in-app assistant uses the provider you already pay for
  (OpenAI, Anthropic, Gemini, xAI, Groq, OpenRouter) or a local model (Ollama, llama.cpp, MLX),
  so nothing has to leave your laptop.

**Compared with the usual ways of giving an agent database access**

| When an agent needs your database… | Paste schema into chat | Raw DB connection for the agent | **Tabular MCP** |
|---|---|---|---|
| Agent sees the real, current schema | No, a stale copy | Yes | **Yes, plus diagrams and FKs** |
| Password stays out of the agent | Yes | No, it sits in `.env` or the prompt | **Yes, OS keychain** |
| Writes need a human | Partly, you copy-paste | No, runs blind | **Yes, approve in-app** |
| Audit trail of agent queries | No | No | **Yes, every call** |
| `EXPLAIN` and profiling for the agent | No | Partly, raw text | **Yes, plan plus bottlenecks** |
| Works through SSH bastion / mTLS | Partly | No, the agent must tunnel | **Yes, handled per connection** |

**Connect an agent in one line**

```bash
claude mcp add tabular -- /path/to/tabular mcp   # Claude Code
tabular mcp --print-config                       # JSON snippet for Cursor, Windsurf, Codex
```

Full details, the tool list and the safety model are in [docs/MCP.md](docs/MCP.md).

![AI Assistant explaining a query step by step next to the result grid](screenshots/ai-assistant.jpg)

## 1. About Tabular
Tabular is a lightweight, native database client built with the `eframe`/`egui` stack. It focuses on instant startup, responsive UI, safe concurrency, and a distraction‑free workflow for developers, data engineers, and DBAs. Unlike web/electron apps, Tabular ships as a single native binary with a small memory footprint while still offering rich features like autocomplete, multiple drivers, query history, export tools, and self‑update.

## 2. Key Features
- **Ultra-Fast & Lightweight**: Native Rust single binary, instant startup (~0.1s), minimal memory footprint (~30-70 MB RAM)
- **Multi-Database Support**: PostgreSQL, MySQL / MariaDB, SQLite, Microsoft SQL Server (TDS), Redis, MongoDB
- **Async Tokio Runtime**: Fully non-blocking query execution, streaming transfers, and background tasks
- **Visual Query Profiler & Execution Graph**: Interactive node graph for `EXPLAIN ANALYZE` (Postgres, MySQL, MSSQL) with Sugiyama hierarchical layout, cost percentages, and automated bottleneck/scan warnings
- **Server-Side GUI Filter Builder**: Construct modular `WHERE` clauses with operator dropdowns (`=`, `!=`, `LIKE`, `IN`, `IS NULL`, `BETWEEN`, `>`, `<`) pushed directly to the server engine
- **1-Click Foreign Key Navigation**: Hyperlinked FK cells to jump immediately to referenced rows or parent tables
- **Multi-Tab Cell Inspector**: Dedicated modal with JSON Tree Formatter, Hex / Binary viewer, Image preview (PNG, JPEG, WebP, SVG), and Raw virtual scrolling text viewer
- **Native Backup & Restore Wizard**: Dump & restore databases with progress streaming, compression (`.sql.gz`, `.tar`, `.dump`), and SQLite pure-Rust backup support
- **Schema Compare**: tables, columns, primary keys, indexes, foreign keys, check constraints, views, routines and triggers, with a forward script and a rollback script (data in dropped columns is not restored; the rollback says so). Scripts run in dependency order, respect the connection's Safety mode, and ask you to type the database name before anything is dropped
- **DBA Processlist & Deadlock Tree Monitor**: Real-time session monitoring with lock hierarchy graphs and 1-click `Kill Process / Cancel Query`
- **User, Role & Privileges Management GUI**: Visual user creation, password updates, and granular database/table permission matrices
- **Enterprise Security**: Custom CA & Client Certificates (mTLS), passphrase-protected Private Keys, and Multi-Hop Bastion Jump (SSH Tunneling)
- **WebAssembly (Wasm) Plugin Runtime**: Pure-Rust sandboxed plugin execution with Host APIs, custom exporters (Parquet, DuckDB), and ORM Model Generators (Diesel, SeaORM, Prisma, TypeORM, SQLAlchemy)
- **Universal Quick Open & Command Palette (`Cmd+P` / `Cmd+K`)**: Instant fuzzy search across tables, views, procedures, saved queries, history, connections, and commands with quick filter pills
- **Semantic Find & Replace**: Editor search with Regex, Match Case, Whole Word, and In-Selection scope support
- **End-to-End Encrypted Cloud Sync (Zero-Knowledge Vault)**: Argon2id KDF, AES-256-GCM encrypted connections and HTTP secrets synced securely across devices and teams
- **Integrated HTTP Client**: REST API tester supporting JSON, form-data, custom auth, headers, and code export
- **Smart Sidebar Tree Search**: Case-insensitive instant filtering across Connections, Queries, History, and HTTP Collections. When searching for a folder name, the folder and all of its contents (connections, queries, history entries, subfolders) remain fully displayed and automatically expanded.
- **MCP Server for AI Agents (`tabular mcp`)**: Built-in Model Context Protocol server so Claude Code, Cursor, Codex and other agent harnesses can list connections, describe schemas (relevance-ranked), run read-only queries, get EXPLAIN plans and lint SQL. Credentials never leave Tabular, every connection is read-only for agents until you raise its access level, risky writes wait for your approval, and every agent call is audited. See [docs/MCP.md](docs/MCP.md).
- **AI Assistant (`Cmd+Shift+A`)**: Schema-aware SQL completion with OpenAI, Anthropic Claude, Google Gemini, xAI, Groq, OpenRouter, GitHub Copilot, local models (Ollama, llama.cpp, MLX), or custom endpoints
- **Editor Tab Drag & Drop Reordering & Pin Tab**: Group and reorder tabs via intuitive horizontal drag-and-drop, pin important queries/tables with 📌, prevent accidental closures, and manage tabs with full context menus
- **Modern Developer SQL Editor**: Context-aware alias resolution (`u.`), Foreign Key auto-join completions, statement-level execution (`Ctrl+Enter`), quick query formatting (`Ctrl+Shift+F`), line comments (`Ctrl+/`), line duplication & moving (`Alt+Up/Down`), active line highlight, and multi-format result clipboard exports (Markdown, JSON, CSV, SQL INSERTs).

---

### Modern Developer SQL Editor (New in v0.17)
Next-generation SQL editing ergonomics tailored for developer velocity and precision:
- **IntelliSense 2.0 & Contextual Autocomplete**:
  - **Contextual Table Alias Resolution**: Automatically maps aliases across single or multi-table queries (e.g., `FROM users u, orders o` or `FROM users u JOIN orders o ON ...`). Typing `u.` instantly suggests columns belonging specifically to the `users` table.
  - **Automated Foreign Key Join Suggestions**: When writing `JOIN ... ON` clauses, relational foreign key conditions are detected from table metadata and surfaced at the very top of autocomplete suggestions (e.g., `orders.user_id = users.id`).
  - **User-Configurable Keyword Casing**: Supports `UPPERCASE` (`SELECT`, `WHERE`), `lowercase` (`select`, `where`), or `Preserve` according to editor preferences.
  - **Visual Completion Iconography**: Distinct category icons for quick identification (⚡ Keywords, 📦 Tables, 🏷️ Columns, 🧩 Functions, 📄 Snippets, 🔧 Parameters).
- **Smart Statement Boundary Parser & Cursor Execution**:
  - **Execute Current Statement (`Ctrl+Enter` / `Cmd+Enter`)**: Runs only the statement enclosing the cursor without requiring manual text selection.
  - **Literal & Comment-Safe Parser**: Built with a dedicated state-machine (`crates/tabular-core/src/query_tools/statement_parser.rs`) that safely ignores semicolons (`;`) inside string literals (`'...'`), quoted identifiers (`"..."`), line comments (`--`), and block comments (`/* ... */`).
- **Ergonomic Shortcuts & Line Actions**:
  - **Line & Block Comment Toggle (`Ctrl+/` / `Cmd+/`)**: Toggles `-- ` comments on cursor line or multi-line selections with exact indentation preservation.
  - **Fast Query Formatting (`Ctrl+Shift+F` / `Cmd+Shift+F`)**: Instantly prettifies SQL queries with standardized indentation and active keyword casing.
  - **Duplicate Lines (`Shift+Alt+Down`)**: Clones the current line or multi-line selection downward.
  - **Move Lines (`Alt+Up` / `Alt+Down`)**: Moves the current line or selection up or down smoothly with cursor offset retention.
  - **Active Line Highlighting**: Soft real-time background indicator on the currently focused editor line.
- **Quick Result Exports to Clipboard**:
  - 1-click export from the query results grid directly to the clipboard:
    - 📋 **Markdown Table**: Clean GitHub-flavored markdown table with aligned column boundaries.
    - 📋 **JSON Array**: Structured JSON array of row objects (`[{"column": "value"}, ...]`).
    - 📋 **CSV**: RFC 4180 compliant CSV format with safe double-quote escaping.
    - 📋 **SQL INSERT Statements**: Ready-to-run `INSERT INTO <table> (...) VALUES (...)` statements.

#### SQL Editor Keyboard Shortcuts
| Action | macOS Shortcut | Linux / Windows Shortcut | Description |
|---|---|---|---|
| **Execute Current Statement** | `Cmd + Enter` | `Ctrl + Enter` | Run statement at cursor (or selection if highlighted) |
| **Format Query** | `Cmd + Shift + F` | `Ctrl + Shift + F` | Prettify SQL with indentation and keyword casing |
| **Toggle Comment** | `Cmd + /` | `Ctrl + /` | Toggle `-- ` comment on current line or selection |
| **Duplicate Line Down** | `Shift + Option + Down` | `Shift + Alt + Down` | Duplicate current line or selection downward |
| **Move Line Up** | `Option + Up` | `Alt + Up` | Move current line or selection upward |
| **Move Line Down** | `Option + Down` | `Alt + Down` | Move current line or selection downward |
| **Universal Quick Open** | `Cmd + P` / `Cmd + K` | `Ctrl + P` / `Ctrl + K` | Fuzzy search tables, queries, history, commands |
| **Find in Editor** | `Cmd + F` | `Ctrl + F` | Search with Regex, Match Case, Whole Word |
| **Replace in Editor** | `Cmd + H` | `Ctrl + H` | Find and replace within editor or selection |
| **AI Assistant** | `Cmd + Shift + A` | `Ctrl + Shift + A` | Schema-aware AI SQL generation & completion |

### Editor Tab Drag & Drop & Tab Pinning (New in v0.15)
Organize and group editor tabs seamlessly to enhance workflow when dealing with many queries, tables, and API requests.
- **Interactive Drag-and-Drop Reordering**: Drag tabs horizontally to reorder them and group related tabs together. Visual feedback includes grabbing cursor, floating badge tooltip with tab title, and a real-time vertical insertion indicator line between candidate slots.
- **Pin Tab (📌)**: Pin essential tabs to keep them docked on the left side of the tab bar. Pinned tabs feature a distinctive 📌 indicator, warm styling tint, and an optional separator dividing pinned from unpinned tabs.
- **Accidental Close Prevention**: Pinned tabs replace the "×" close button with the pin icon so they cannot be accidentally closed during rapid navigation. Clicking the pin icon directly unpins the tab.
- **Quick Hover Pin Button**: Hovering over any unpinned tab reveals a convenient quick-pin button beside the close icon.
- **Smart Boundary Synchronization**: Dragging an unpinned tab into the pinned region automatically pins it, and dragging a pinned tab past the pinned zone automatically unpins it.
- **Full Tab Context Menu**: Right-click on any tab to access:
  - 📌 **Pin Tab** / 📌 **Unpin Tab**
  - ⬅ **Move Tab Left** / ➡ **Move Tab Right**
  - ✕ **Close Tab**
  - **Close Other Tabs** (safely preserves pinned tabs)
  - **Close Tabs to the Right** (safely preserves pinned tabs)
- **Middle-Click to Close**: Middle-clicking any unpinned tab quickly closes it.

### Smart Sidebar Tree Search & Folder Content Preservation
Instant in-memory filtering for all sidebar navigation panels (Connections, Saved Queries, History, and HTTP Collections).
- **Folder Search Preservation**: When typing a search query matching a folder name (such as custom connection folders, query categories, date folders, or HTTP collection folders), the matching folder is displayed and automatically expanded with all of its child contents intact.
- **Hierarchical Context**: When searching for specific tables, queries, or history items, the sidebar displays matching items while maintaining their parent directory structure for clear visual context.

### Visual Query Profiler (New in v0.13)
Analyze and optimize slow queries with interactive visual graphs instead of deciphering raw JSON outputs.
- Supports PostgreSQL (`EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)`), MySQL (`EXPLAIN FORMAT=JSON`), and Microsoft SQL Server ShowPlan.
- Hierarchical Sugiyama layout with smooth pan and zoom canvas.
- Node coloring by total cost percentage (highlighting bottlenecks in red).
- Instant warning triggers for Sequential Scans on large tables, Cartesian Products, and Disk Spills.

### Server-Side GUI Filter Builder & FK Navigation (New in v0.13)
Filter and navigate large data grids with speed and ease.
- **Server-Side Filter Builder**: Builds dynamic parameter-safe `WHERE` conditions pushed directly to the database query.
- **Foreign Key Hyperlinks**: 1-click jump from FK cell values to parent or related child rows.
- **Pin & Freeze Columns**: Lock critical identifier columns while scrolling wide tables horizontally.
- **Multi-Tab Value Inspector**: Deep dive into cell payloads (JSON trees, Hex binary, image rendering, virtual text).

### Native Backup & Restore Wizard (New in v0.13)
Comprehensive database lifecycle management from within Tabular.
- Native wrappers for `pg_dump`, `pg_restore`, `mysqldump`, and `sqlite3_backup`.
- Background async stream runner with real-time byte counters and stdout/stderr logs.
- Export to `.sql`, `.sql.gz`, `.tar`, and `.dump` formats.
- Context menu integration: Right-click any database in the sidebar → "💾 Backup Database..." or "📥 Restore Database...".

### Real-Time DBA Processlist & User Management (New in v0.13)
Monitor database health and manage access rights.
- **Processlist & Lock Tree**: Inspect active queries, detect blocked transactions and deadlocks, and terminate unruly queries (`KILL PID`).
- **User & Privileges GUI**: Create database accounts, alter passwords, and manage object permissions (`SELECT`, `INSERT`, `UPDATE`, `DELETE`, `EXECUTE`).

### WebAssembly Plugin Runtime (New in v0.13)
Extend Tabular with lightweight sandboxed Wasm modules (`wasmi` engine).
- **Host APIs**: Read selected rows, access schema definitions, stream output, and write logs.
- **Starter Plugins**: Apache Parquet & DuckDB export, ORM model generation for Rust (Diesel/SeaORM), TypeScript (Prisma/TypeORM), and Python (SQLAlchemy).
- **Plugin Manager Modal**: Browse plugin catalog, run custom WAT/WASM modules, and view generated artifacts.

### End-to-End Encrypted Cloud Sync (New in v0.12)
- Zero-Knowledge Vault with client-side **Argon2id** and **AES-256-GCM** encryption.
- Multi-user team sharing with **X25519** sealed boxes.
- Server (`tabular-server`) stores only ciphertext it cannot read.
- **Instant Account Profile Synchronization**: Upon completing OAuth login (Google, GitHub) or manual token authentication, account details (display name, username, phone number, and avatar image) are immediately propagated to the active Account & Profile dialog without requiring reopening the modal.


### AI Assistant (Cmd+Shift+A)
Context‑aware AI chat integrated directly into the query editor.
- **Multiple CLI Agents & HTTP APIs simultaneously** (Settings → AI Assistant):
  - **HTTP API** with your own key: **OpenAI (ChatGPT)**, **Anthropic (Claude)**, **Google Gemini**, **xAI (Grok)**, **Groq**, **OpenRouter**, **GitHub Copilot/Models**, or any **OpenAI‑compatible** endpoint. Local servers (**Ollama**, **llama.cpp**, **MLX**) work without a key.
  - **CLI coding agents** — configure multiple agents on the same machine (**Antigravity (`agy`)**, **Claude Code (`claude`)**, **Gemini CLI (`gemini`)**, and custom commands) with per-agent model, reasoning effort, extra arguments, and enabled status.
- **Chat Target Picker**: When multiple agents or API are enabled, pick the active agent directly in the chat panel header. Chat history is preserved seamlessly when switching agents.
- **Agent Attribution**: Responses in chat bubbles and Markdown exports are tagged with the answering agent label (e.g. `Assistant (agy · gemini-3.8-flash-low)`).
- **Default Target**: Select which agent or API powers non-chat features like the inline `--AI` SQL block and HTTP Client AI generation.
- **Database Access via MCP**: With CLI agents, inspect databases through Tabular's MCP server (`tabular mcp`, read‑only by default): Claude Code receives it per request; `agy` and `gemini` register it via the Settings tab.
- **Editor context**: the active tab (and its selection) is always sent; attach any other open SQL tabs with **+ Attach tab**.
- **Live edit**: when the agent writes a query for a tab it lands in that tab while streaming; every edit has **Revert**, and live edit can be turned off in favour of an **Apply** button.
- Automatically injects the relevant schema (tables + columns, vector‑ranked) as context.

### Redis Browser
Dedicated visual key explorer for Redis connections.
- Auto-detects standalone vs. cluster mode.
- Type filtering: String, Hash, List, Set, Sorted Set, Stream.
- Key preview panel with TTL and memory size labels.

### Built‑in HTTP Client
Lightweight REST/HTTP testing panel available as a tab alongside SQL results.
- GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS methods.
- Auth: Bearer token, Basic Auth, API Key header.
- Syntax-highlighted response viewer and code generator.

## 3. Supported Databases
| Category   | Engines / Protocols |
|------------|----------------------|
| Relational | PostgreSQL, MySQL/MariaDB, SQLite, Microsoft SQL Server |
| Document   | MongoDB (BSON & compression) |
| Key/Value  | Redis (standalone & cluster async manager) |

Notes:
- Microsoft SQL Server uses `mssql-client` (TDS over TLS)
- Older SQL Server versions (2005 – 2008 R2, or unpatched 2012/2014) only speak TLS 1.0/1.1, which
  Tabular refuses. Set **Encryption → Disabled (legacy server)** in the connection form (the same as
  jTDS with its default `ssl=off`); login and data then travel unencrypted, so use it on a trusted
  network or through the SSH tunnel. **TDS Version** can be pinned (7.1 – 7.4) when auto negotiation
  fails. Grid paging and table export switch from `OFFSET/FETCH` to `TOP`/`ROW_NUMBER()` automatically
  on servers older than 2012. SQL Server 2000 is not supported (no `sys.*` catalog views).
- Redis uses pooled async connection managers
- SQLite runs in‑process (bundled `libsqlite3-sys` file mode)

## 4. Installation

### Option A: Download Prebuilt Release (Recommended)
1. Visit: https://github.com/tabular-id/tabular/releases
2. Download the bundle for your platform:
    - macOS: `.dmg` (notarized) or `.pkg`
    - Linux: `.tar.gz`, `.deb`, or Flatpak
    - Windows: `.zip` / installer
3. (macOS) Drag `Tabular.app` into `/Applications`.
4. Run Tabular.

### Option B: Build From Source
General requirements:
- Rust (stable; https://rustup.rs)
- Cargo (bundled with rustup)
- Clang/LLVM (for bindgen / native crates)
- libclang headers (Linux)
- pkg-config, OpenSSL dev packages (Linux)

#### Arch Linux
```bash
sudo pacman -Syu --needed base-devel clang llvm pkgconf
export LIBCLANG_PATH=/usr/lib
git clone https://github.com/tabular-id/tabular.git
cd tabular/tabular-client
cargo build --release
```

#### Ubuntu / Debian
```bash
sudo apt update
sudo apt install -y build-essential clang libclang-dev pkg-config
git clone https://github.com/tabular-id/tabular.git
cd tabular/tabular-client
cargo build --release
```

#### macOS
```bash
xcode-select --install
git clone https://github.com/tabular-id/tabular.git
cd tabular/tabular-client
cargo build --release
```

### Run
```bash
./target/release/tabular
```

### Optional Environment Variables
| Variable         | Purpose                             | Example                      |
|------------------|-------------------------------------|------------------------------|
| TABULAR_DATA_DIR | Override data directory location    | /data/tabular                |
| RUST_LOG         | Enable logging                      | RUST_LOG=info ./tabular      |

## 5. macOS Notarized / Signed Builds
For distributing outside the Mac App Store:
```bash
export APPLE_ID="your-apple-id@example.com"
export APPLE_PASSWORD="app-specific-password"
export APPLE_TEAM_ID="TEAMID"
export APPLE_BUNDLE_ID="id.tabular.database"
export APPLE_IDENTITY="Developer ID Application: Your Name (TEAMID)"
export NOTARIZE=1
./build.sh macos --deps
```

## 6. Data Directory (Configurable)
Default location: `~/.tabular`

Contents of the data directory:
- `preferences.*` — UI & app settings
- `cache.*` — metadata & driver caches (SQLite)
- `queries/` — saved queries
- `history/` — executed query history
- `http_state/` — HTTP client collections & environments

## 7. Development Guide
### Project Layout
Cargo workspace with three crates: the GUI at the repo root, headless code in
`crates/tabular-core`, and leaf modules in `crates/tabular-base`
(see `docs/adr/0074-multi-crate-workspace.md`).
```
src/                          # crate `tabular`: GUI (eframe/egui) and the binary
├── main.rs                   # App entrypoint
├── window_egui/              # Main UI / egui shell & sub-modules
├── data_table/               # High-performance data grid & inspector
│   ├── export_clipboard.rs   # Quick clipboard formatters (Markdown, JSON, CSV, SQL INSERT)
│   ├── filter_sort.rs        # Server-side SQL filter builder & sorting
│   ├── inspector.rs          # Multi-tab JSON, Hex, Image & Text inspector
│   ├── render_data.rs        # Grid rendering, FK hyperlinks, column freeze
│   └── pagination.rs         # Paginated streaming
├── query_profiler_view/      # Visual EXPLAIN graph & plan comparison views
├── dialog_backup_restore.rs  # Visual Backup & Restore wizard modal
├── dba_monitor.rs            # Real-time processlist & lock tree monitor
├── user_manager.rs           # User, role & permission management GUI
├── plugin_runtime/           # WebAssembly (wasmi) plugin execution engine
│   ├── engine.rs             # Sandbox runtime & Host API bindings
│   ├── manager.rs            # Plugin registry & lifecycle
│   ├── templates/            # Parquet, DuckDB & ORM starter templates
│   └── ui.rs                 # Plugin manager & artifact viewer modal
├── quick_open.rs             # Universal Quick Open palette (Cmd+P / Cmd+K)
├── editor.rs                 # Custom editor widget, active line highlight, shortcuts
├── editor_autocomplete_new.rs # IntelliSense 2.0 (alias resolution, FK auto-joins, casing)
├── sync/                     # E2EE Cloud Sync & zero-knowledge vault
├── http_client.rs            # Built-in REST/HTTP tester
├── redis_browser.rs          # Redis visual key browser
└── gui_glue/                 # GUI glue for core types (pools, icons, fonts)

crates/tabular-core/src/      # headless: no egui/eframe; used by the GUI, MCP agents and the CLI
├── agent/                    # MCP server and agent tools
├── connection/               # Pools (SSH/TLS) and query execution
├── driver_*.rs               # Database drivers (Postgres, MySQL, SQLite, MSSQL, Redis, Mongo)
├── query_profiler/           # EXPLAIN parsers, plan compare/history, bottleneck detector
├── query_tools/              # SQL developer ergonomics & statement tools
│   ├── mod.rs                # Formatter with keyword casing & snippet registry
│   ├── statement_parser.rs   # Intelligent statement boundary & cursor finder
│   └── text_actions.rs       # Line comment toggle, duplicate lines, move lines
├── backup_restore.rs         # Native dump/restore runner (pg_dump, mysqldump, sqlite)
├── ssh_tunnel.rs             # Multi-hop SSH bastion tunneling & mTLS
└── query_ast/                # Database-agnostic AST query optimizer & emitter

crates/tabular-base/src/      # leaf modules: tokio runtime, Dev Toolbox, log viewer, terminal, file viewer
```

### Quick Start (Dev)
```bash
git clone https://github.com/tabular-id/tabular.git
cd tabular/tabular-client
cargo run
```

### Common Tasks
| Action        | Command                          |
|---------------|----------------------------------|
| Build debug   | `cargo build`                    |
| Run           | `cargo run`                      |
| Test          | `cargo test --workspace`         |
| Test (headless only) | `cargo test -p tabular-core` |
| Lint (clippy) | `cargo clippy --workspace --all-targets -- -D warnings` |
| Format        | `cargo fmt`                      |
| Release build | `cargo build --release`          |
| API Integration Test | `bash test_api.sh`        |

### API & Backend Integration Testing
To test the Tabular synchronization and authentication HTTP API endpoints (server health check, OAuth ticket polling, token refresh, user profile update, and user search):

```bash
# Execute against the default production endpoint (https://api.tabular.id)
bash test_api.sh

# Or execute against a local or staging server
API_URL=http://localhost:8080 ./test_api.sh
```


## 8. Core Dependencies (Crates)
| Purpose        | Crate |
|----------------|-------|
| UI & App Shell | `eframe`, `egui_extras`, `egui_commonmark` |
| Async Runtime  | `tokio`, `futures`, `futures-util` |
| Relational DB  | `sqlx` (postgres, mysql, sqlite), `mssql-client`, `mssql-driver-pool` |
| Key-Value & Doc| `redis`, `mongodb`, `bson` |
| Plugin Runtime | `wasmi` (pure-Rust WebAssembly engine) |
| E2EE Crypto    | `argon2`, `aes-gcm`, `sha2`, `chacha20poly1305` |
| Data Formats   | `serde`, `serde_json`, `chrono`, `rust_decimal`, `hex`, `csv`, `rust_xlsxwriter`, `flate2`, `tar`, `zip` |
| Parser & Trees | `tree-sitter`, `tree-sitter-json`, `tree-sitter-javascript`, `sqlformat` |
| Dialogs & OS   | `rfd`, `dirs`, `semver`, `reqwest` |

Current package version: **0.17.0**.

## 9. Contributing
Contributions are welcome (bug fixes, new drivers, UI, performance). Suggested workflow:
1. Fork & create a feature branch.
2. Run `cargo fmt && cargo clippy` before committing.
3. Ensure test suite passes: `cargo test`.
4. Open a PR with a concise description & screenshots (for UI changes).

## 10. Troubleshooting
| Issue                           | Hint                                               |
|---------------------------------|----------------------------------------------------|
| Build fails: clang not found    | Install clang / set `LIBCLANG_PATH`                |
| TLS errors on connect           | Verify certificates, CA bundle, or mTLS keys       |
| SQLite file locked              | Close other processes; check file permissions      |
| Backup binary not found         | Ensure `pg_dump` or `mysqldump` is in system PATH  |

## 11. Roadmap (High level)

### Recently Shipped ✅
- **Result Charts, Map View & EXPLAIN Compare**: Bar/line/area/scatter charts over any result with X/Y picking and Sum/Avg/Count/Min/Max aggregation; a map for PostGIS/MySQL geometry, WKT and GeoJSON columns (OpenStreetMap basemap, toggleable); EXPLAIN self-cost/self-time/rows bar chart; plan history per query with pinning and per-node cost/time deltas
- **Modern Developer SQL Editor & IntelliSense 2.0**: Context-aware alias resolution (`u.`), Foreign Key auto-join completions, statement-level execution (`Ctrl+Enter`), quick query formatting (`Ctrl+Shift+F`), line comments (`Ctrl+/`), line duplication & moving (`Alt+Up/Down`), active line highlight, and multi-format result clipboard exports (Markdown, JSON, CSV, SQL INSERTs) (v0.17)
- **Editor Tab Drag & Drop & Tab Pinning**: Interactive tab reordering, 📌 pinned tabs with accidental close prevention, smart boundary synchronization, and full context menus (v0.15)
- **Smart Sidebar Tree Search & Folder Content Preservation**: Case-insensitive filtering across Connections, Queries, History, and Collections while preserving parent hierarchies and expanding folders (v0.14)
- **Visual Query Profiler**: Interactive Sugiyama cost tree graph with bottleneck alerts (v0.13)
- **Server-Side GUI Filter Builder**: Dynamic SQL WHERE builder with operator dropdowns (v0.13)
- **Foreign Key Hyperlink Navigation**: 1-click jump to referenced parent/child rows (v0.13)
- **Dedicated Multi-Tab Inspector Modal**: JSON Tree, Hex Editor, Image Renderer, Virtual Text (v0.13)
- **Native Backup & Restore Wizard**: Full dump and restore with async stream tracking (v0.13)
- **Schema Compare**: Full schema diff (columns, keys, indexes, checks, views, routines, triggers) with forward and rollback scripts (v1.18; column and primary-key diff since v0.13)
- **DBA Processlist & Deadlock Tree**: Live query monitoring and session termination (v0.13)
- **User & Privileges Management GUI**: Account creation, password update, and permission matrix (v0.13)
- **WebAssembly Plugin Runtime**: Sandboxed Wasm extensions, Parquet/DuckDB export, and ORM generator (v0.13)
- **Universal Quick Open (`Cmd+P` / `Cmd+K`)**: Rapid navigation across tables, queries, history, and actions (v0.13)
- **Semantic Find & Replace**: Regex and scoped search in query editor (v0.13)
- **End-to-End Encrypted Cloud Sync**: Zero-Knowledge Vault with Argon2id + AES-256-GCM (v0.12)
- **AI Assistant**: Multi-provider schema-aware SQL generation (v0.6)
- **Redis Visual Key Browser**: Full cluster & standalone key viewer (v0.7)
- **Diagram Group Repositories**: Link a diagram group to a project folder or git URL and let the AI suggest the tables the code uses ([docs](docs/DIAGRAM_GROUP_REPOSITORY.md))

### Upcoming
- Automated Database Diagram / ERD interactive editor
- Step-by-step Stored Procedure & PL/pgSQL visual debugger
- Native iPadOS touch-optimized UI layout
- Windows signed installer package (MSI / AppX)

## 12. License
This project is dual‑licensed:
1) GNU Affero General Public License v3 (AGPL‑3.0) — see `LICENSE-AGPL`
2) Commercial License — contact PT. Vneu Teknologi Indonesia (see `LICENSE`)

## 13. Changelog

### v0.17.0 (Modern Developer SQL Editor & IntelliSense 2.0)
- **Intelligent SQL Statement Parser & Cursor Execution**:
  - Implemented boundary extractor state-machine (`crates/tabular-core/src/query_tools/statement_parser.rs`) that safely handles semicolons (`;`) inside string quotes (`'...'`), quoted identifiers (`"..."`), line comments (`--`), and block comments (`/* ... */`).
  - Added `find_statement_at_cursor` enabling statement-level execution with `Ctrl+Enter` / `Cmd+Enter` without requiring manual block selection.
- **IntelliSense 2.0 & Autocomplete Engine (`src/editor_autocomplete_new.rs`)**:
  - Multi-clause alias resolution: extracts aliases across `FROM`, `JOIN`, `UPDATE`, `INTO`, and comma-separated joins (e.g. `FROM users u, orders o`), enabling `u.` to suggest columns for `users`.
  - Automatic Foreign Key join completion: detects relational foreign key definitions on `JOIN ... ON` and surfaces recommended join predicates with highest priority.
  - Configurable SQL keyword casing: supports `UPPERCASE`, `lowercase`, or `Preserve` matching editor settings.
  - Visual icons for completion candidates: ⚡ Keyword, 📦 Table, 🏷️ Column, 🧩 Function, 📄 Snippet, 🔧 Parameter.
- **Ergonomic Text Actions (`crates/tabular-core/src/query_tools/text_actions.rs` & `src/editor.rs`)**:
  - Line & block comment toggle (`Ctrl+/` / `Cmd+/`): smart addition and removal of `-- ` with exact indentation retention.
  - Line duplication (`Shift+Alt+Down`): clones single or multi-line selections downwards.
  - Move lines (`Alt+Up` / `Alt+Down`): moves current line or multi-line selection up or down with automatic cursor position tracking.
  - Active line highlighting: subtle visual indicator on the currently active line for improved focus.
  - Instant query formatting (`Ctrl+Shift+F` / `Cmd+Shift+F`): fast SQL prettification adhering to keyword casing preferences.
- **Quick Result Exports to Clipboard (`src/data_table/export_clipboard.rs`)**:
  - 1-click clipboard formatting for query results as Markdown Table, JSON Array, RFC 4180 escaped CSV, and SQL `INSERT INTO` statements.
- **App Store & Moderation Compliance**:
  - Added user reporting and blocking moderation UI, and iOS self-update guards for platform compliance.

### v0.16.3
- **Batch Metadata Pre-fetching**: Optimized MySQL schema metadata retrieval with batch pre-fetching, speeding up table and column inspection on large databases.

### v0.15.0
- **Editor Tab Drag & Drop Reordering**: Reorder and organize editor tabs intuitively with visual insertion indicator line and floating tooltip badges.
- **Tab Pinning (📌)**: Pin essential query and table tabs to dock them on the left, prevent accidental closing, and maintain focus.
- **Tab Context Menu**: Full right-click context menu with Pin/Unpin, Move Left/Right, Close, Close Other Tabs, and Close Tabs to the Right.

### v0.14.0
- **Smart Sidebar Tree Search**: Instant filtering for connections, queries, history, and collections. Searching for a folder retains and automatically expands the folder and all its child items.

### v0.13.1
- **Account & Profile Instant Sync**: Resolved issue where completed Account Information (display name, username, phone number, and avatar) did not update immediately upon completing OAuth login (Google, GitHub) or manual token authentication in the open Account & Profile modal. All profile form buffers now sync instantly via `sync_profile_inputs_from_account`.
- **API Test Suite**: Added `test_api.sh` cURL test suite to automate verification of backend sync and auth endpoints.


### v0.13.0 (Master Powerhouse Release)
- **Visual Query Profiler**: Interactive tree graph for `EXPLAIN ANALYZE` (Postgres, MySQL, MSSQL) with Sugiyama layout, cost percentage visualization, and automated bottleneck warnings.
- **Server-Side GUI Filter Builder**: Dynamic SQL WHERE generator with support for multi-condition groups and operator selectors.
- **Foreign Key Navigation**: 1-click hyperlink jump on FK columns directly to referenced rows.
- **Multi-Tab Value Inspector**: Dedicated inspector modal featuring JSON Tree Formatter, Hex/Binary viewer, Image preview (PNG, JPEG, WebP, SVG), and Raw virtual text.
- **Native Backup & Restore Wizard**: Visual dump/restore manager supporting `pg_dump`, `mysqldump`, and SQLite backup APIs with compression and live log monitoring.
- **Schema Compare**: Compares two databases object by object and generates a forward script and a rollback script per target dialect.
- **DBA Process Monitor**: Real-time processlist, lock dependency tree, and 1-click query termination (`KILL PID`).
- **User & Permissions GUI**: User account management and granular database/table permission matrices.
- **Enterprise Security**: mTLS support with custom CA, Client Certificate, and encrypted Private Keys, plus Multi-Hop SSH Bastion Tunneling.
- **WebAssembly Plugin Runtime**: `wasmi` Wasm engine with Host API, starter plugins for Apache Parquet/DuckDB export and ORM model generation (Diesel, SeaORM, Prisma, TypeORM, SQLAlchemy).
- **Universal Quick Open (`Cmd+P` / `Cmd+K`)**: Fast category-filtered fuzzy search for tables, views, procedures, saved queries, history, connections, and commands.
- **Editor Find & Replace**: Floating search panel with Regex, Case Sensitivity, Whole Word, and In-Selection search.

### v0.12.0
- **End-to-End Encrypted Cloud Sync**: Zero-Knowledge Vault with Argon2id KDF, AES-256-GCM encryption, and X25519 team key sharing.
- Query pool cancellation and 30-second timeout handling.
- SQLite metadata cache corruption self-healing and conflict handling.
- Synchronous app icon initialization.

### v0.11.x
- Async startup enhancements and team workspace collaboration.
- Table structure editor and index manager improvements.

### v0.10.x
- Multi-query tab management and editor performance tuning.
- Native file dialog upgrades and connection caching.

### v0.7.0
- **Redis Browser**: Visual key explorer with type filters, full-text key search, and preview panel with TTL/size metrics.
- **Redis Cluster Support**: Auto-detects standalone vs cluster mode; scans master nodes automatically.

### v0.6.x
- **AI Assistant (`Cmd+Shift+A`)**: Schema-aware SQL generation powered by OpenAI, Claude, Gemini, xAI, Groq, OpenRouter, Copilot, local models (Ollama, llama.cpp, MLX), or custom endpoints.
- Primary key detection fallback chain improvements.

### v0.5.x
- **Built-in HTTP Client**: REST API tester with headers, body, auth, and state persistence.
- **Connection Folders**: Named folders with drag-and-drop reordering.
- **Inline Date/Time Editing**: Native picker for date/datetime cells in data grid.

## 14. Acknowledgements
Built with the Rust ecosystem. egui & sqlx projects are especially instrumental.

---
Made with Rust 🦀 for people who love fast, native tools.

## 15. Further Documentation

- [Building for each platform](docs/BUILD.md)
- [Query AST architecture](docs/QUERY_AST.md)
- [Plugin development (new database engines)](docs/PLUGIN_DEVELOPMENT.md)
- [Adding a built-in database driver (legacy)](docs/ADDING_A_DATABASE.md)
- [MCP server for AI agents](docs/MCP.md)
- Architecture decisions: [docs/adr/](docs/adr/)

Join us at Telegram

![Telegram Group](screenshots/telegram.png)
