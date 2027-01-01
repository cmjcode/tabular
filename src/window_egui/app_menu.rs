//! Menu bar aplikasi: File, Edit, View, Database, Project, Tools, Help.
//!
//! Sebelumnya fitur hanya bisa dicapai lewat popup gear, menu konteks sidebar,
//! atau command palette. Menu bar ini memakai eksekutor yang sama dengan
//! palette (`editor::execute_command`) sehingga satu perintah selalu berperilaku
//! sama dari mana pun dipanggil. Perintah yang sebelumnya hanya ada di menu
//! konteks (Backup, Restore, Schema Compare, ...) ditambahkan di [`run_extra_command`]
//! dan juga muncul di palette lewat [`PALETTE_COMMANDS`].

use eframe::egui;

use super::Tabular;
use crate::keymap::Action;

/// Satu baris menu.
enum Entry {
    /// `(label, kunci perintah, shortcut keymap)`.
    Item(&'static str, &'static str, Option<Action>),
    Separator,
}

use crate::platform_caps::{self, Capability, MOBILE};
use Entry::{Item, Separator};

/// Tanpa multi-viewport (iPad) egui menanam jendela tambahan di dalam aplikasi.
const RESULT_WINDOW_LABEL: &str = if MOBILE {
    "Open Result in Floating Panel"
} else {
    "Open Result in New Window"
};
const TAB_WINDOW_LABEL: &str = if MOBILE {
    "Move Tab to Floating Panel"
} else {
    "Move Tab to New Window"
};

/// Struktur menu. Label diakhiri "…" bila membuka dialog.
#[rustfmt::skip]
const MENUS: &[(&str, &[Entry])] = &[
    ("File", &[
        Item("New Query Tab", "Query: New Tab", Some(Action::NewTab)),
        Item("Open SQL File…", "Query: Open SQL File...", Some(Action::OpenFile)),
        Item("Open File…", "File: Open File...", None),
        Item("Open Log File…", "Logs: Open Log File...", None),
        Item("Open Data File…", "Data: Open Data File", None),
        Separator,
        Item("Save", "Query: Save Tab", Some(Action::SaveTab)),
        Item("Close Tab", "Query: Close Tab", Some(Action::CloseTab)),
        Item("Reopen Closed Tab", "Tabs: Reopen Closed Tab", Some(Action::ReopenClosedTab)),
        Separator,
        Item("Import Data into Table…", "Data: Import CSV", None),
        Item("Export Results…", "Data: Export with Options", None),
        Separator,
        Item("Export App Data (ZIP)…", "File: Export All Data (ZIP)", None),
        Item("Import App Data (ZIP)…", "File: Import All Data (ZIP)", None),
    ]),
    ("Edit", &[
        Item("Find and Replace", "Editor: Toggle Find & Replace", Some(Action::FindReplace)),
        Item("Go to Definition", "Editor: Go to Definition", Some(Action::GoToDefinition)),
        Item("Rename Symbol", "Editor: Rename Symbol", Some(Action::RenameSymbol)),
        Separator,
        Item("Next Problem", "Editor: Next Problem", Some(Action::NextProblem)),
        Item("Previous Problem", "Editor: Previous Problem", Some(Action::PrevProblem)),
        Item("Quick Fix", "Editor: Quick Fix", Some(Action::QuickFix)),
        Item("Show Hover Info", "Editor: Show Hover Info", Some(Action::ShowHover)),
        Item("Show Problems", "Editor: Show Problems", None),
        Item("Toggle Error Checking While Typing", "Editor: Toggle Live Error Checking", None),
        Item("Toggle Style and Performance Suggestions", "Editor: Toggle Lint Suggestions", None),
        Separator,
        Item("Toggle Word Wrap", "Editor: Toggle Word Wrap", None),
        Item("Toggle Line Numbers", "Editor: Toggle Line Numbers", None),
        Item("Vim Mode", "Editor: Toggle Vim Mode", None),
        Separator,
        Item("Fold / Unfold at Cursor", "Editor: Toggle Fold", Some(Action::ToggleFold)),
        Item("Fold All", "Editor: Fold All", Some(Action::FoldAll)),
        Item("Unfold All", "Editor: Unfold All", Some(Action::UnfoldAll)),
        Item("Toggle Bookmark", "Editor: Toggle Bookmark", Some(Action::ToggleBookmark)),
        Item("Next Bookmark", "Editor: Next Bookmark", Some(Action::NextBookmark)),
        Item("Previous Bookmark", "Editor: Previous Bookmark", Some(Action::PrevBookmark)),
        Item("Go to Bookmark…", "Editor: Go to Bookmark...", None),
        Item("Edit SQL Snippets…", "Editor: Edit SQL Snippets...", None),
        Separator,
        Item("Preferences…", "Preferences: Settings", Some(Action::OpenSettings)),
        Item("Labs…", "Preferences: Labs", None),
        Item("Search Settings…", "Settings: Search", None),
    ]),
    ("View", &[
        Item("Command Palette…", "View: Command Palette", Some(Action::QuickOpen)),
        Item("Toggle Sidebar", "View: Toggle Sidebar", None),
        Item("Toggle AI Assistant", "View: Toggle AI Assistant", Some(Action::ToggleAiPanel)),
        Item("Toggle Query History", "View: Toggle Query History", None),
        Item("Toggle Terminal", "View: Toggle Terminal", Some(Action::ToggleTerminal)),
        Item("Toggle Auto-Hide Menu Bar", "View: Toggle Auto-Hide Menu Bar", None),
        Item("Toggle Status Bar", "View: Toggle Status Bar", None),
        Item("Toggle Key Row Above Keyboard", "View: Toggle Touch Key Row", None),
        Item(
            "Show All Activity Bar Items",
            "View: Show All Activity Bar Items",
            None,
        ),
        Item("Performance Overlay", "View: Toggle Performance Overlay", None),
        Item(
            RESULT_WINDOW_LABEL,
            "View: Open Result in New Window",
            None,
        ),
        Item(TAB_WINDOW_LABEL, "View: Move Tab to New Window", None),
        Item("Grid Select Mode", "Grid: Toggle Select Mode", None),
        Item("Notifications", "View: Notifications", None),
        Item("Background Tasks", "View: Background Tasks", None),
        Item("Query Insights", "Query: Insights (Most Run / Slowest)", None),
        Item("Harness History…", "History: Harness History", None),
        Item("Merge Requests Assigned to Me", "Git: Merge Requests Assigned to Me", None),
        Item("Recommend Queries…", "History: Recommend Queries", None),
        Separator,
        Item("Next Tab", "Tabs: Next Tab", Some(Action::NextTab)),
        Item("Previous Tab", "Tabs: Previous Tab", Some(Action::PrevTab)),
        Item("Switch to Last Used Tab", "Tabs: Switch to Last Used Tab", None),
        Separator,
        Item("Split Right", "View: Split Right", Some(Action::ToggleSplit)),
        Item("Close Split", "View: Close Split", None),
        Item("Focus Other Pane", "View: Focus Other Pane", Some(Action::FocusOtherPane)),
        Item("Swap Panes", "View: Swap Panes", None),
        Separator,
        Item("Refresh", "View: Refresh", Some(Action::Refresh)),
        Item("Color Theme…", "Preferences: Color Theme", None),
        Item("Match System Appearance", "View: Match System Appearance", None),
        Item("Liquid Glass", "View: Toggle Liquid Glass", None),
        Item("Open Themes Folder", "View: Open Themes Folder", None),
        Item("Reload Custom Theme", "View: Reload Custom Theme", None),
        Separator,
        Item("Zoom In", "View: Zoom In", None),
        Item("Zoom Out", "View: Zoom Out", None),
        Item("Actual Size", "View: Actual Size", None),
    ]),
    ("Database", &[
        Item("New Connection…", "Database: New Connection", None),
        Item("Import Connections from DBeaver…", "Database: Import from DBeaver", None),
        Item("Import Connections from DataGrip…", "Database: Import from DataGrip", None),
        Item("Import Connections from TablePlus…", "Database: Import from TablePlus", None),
        Item("SSH & Credential Profiles…", "Database: Manage Profiles", None),
        Item("Add Sample Database", "Database: Add Sample Database", None),
        Item("Edit Connection…", "Database: Edit Connection", None),
        Item("Refresh Connection", "Database: Refresh Connection", None),
        Item("New MongoDB Query", "Database: New MongoDB Query", None),
        Item("Redis Pub/Sub Monitor", "Redis: Pub/Sub Monitor", None),
        Separator,
        Item("Run Query", "Query: Run", Some(Action::RunQuery)),
        Item("Run Statement at Cursor", "Query: Run Statement at Cursor", None),
        Item("Run All", "Query: Run All", None),
        Item("Run Without Row Limit", "Query: Run Without Row Limit", None),
        Item("Pin Result", "View: Toggle Pin Result", None),
        Item("Explain Query", "Query: Explain", Some(Action::ExplainQuery)),
        Item("Stop Fetching", "Query: Stop Fetching", Some(Action::StopQuery)),
        Item("Toggle Manual Commit", "Transaction: Begin / Toggle", Some(Action::ToggleTransactionMode)),
        Item("Commit", "Transaction: Commit", None),
        Item("Roll Back", "Transaction: Rollback", None),
        Separator,
        Item("Backup Database…", "Database: Backup", None),
        Item("Restore Database…", "Database: Restore", None),
        Item("Copy Database…", "Database: Copy Database", None),
        Item("Schema Compare…", "Database: Schema Compare", None),
        Item("Generate Test Data…", "Database: Generate Test Data", None),
        Item("Transfer Tables…", "Data: Transfer Tables", None),
        Item("Compare Two Tables…", "Data: Compare Data", None),
        Separator,
        Item("Users and Privileges", "DBA: Manage Users & Privileges", None),
        Item("Process Monitor", "DBA: Live Process Monitor", None),
        Item("Server Dashboard", "DBA: Server Dashboard", None),
        Item("Lock Tree", "DBA: Deadlock & Lock Tree", None),
    ]),
    ("Project", &[
        Item("Project Home", "Project: Home", None),
        Item("Environments Matrix", "Project: Environments Matrix", None),
        Item("Test Data…", "Database: Generate Test Data", None),
        Item("Table Trail…", "Project: Table Trail", None),
        Separator,
        Item("Database Diagram", "Project: Database Diagram", None),
        Item("Data Dictionary…", "Diagram: Data Dictionary…", None),
        Item("Integration Tests", "Project: Integration Tests", None),
        Item(
            "Quick Test from Repository (AI)",
            "Project: Quick Test from Repository",
            None,
        ),
        Item("Data Health", "Project: Data Health", None),
        Item("Security Audit", "Project: Security Audit", None),
        Item("Active API Tests…", "Project: Active API Tests", None),
        Item("Audit Schedule…", "Project: Security Audit Schedule", None),
        Item("API Documentation…", "Project: API Documentation", None),
        Item("Migrations", "Project: Migrations", None),
        Item("Run Test Suite", "Tests: Run Suite", None),
        Item("Test Data Set…", "Tests: Data Set", None),
        Item("OpenAPI Contract…", "Tests: Set OpenAPI Contract", None),
        Item("Run Load Test", "Tests: Run Load Test", None),
        Item("Set Up from Git Folder…", "Project: Set Up from Git Folder", None),
    ]),
    ("Diagram", &[
        Item("Undo", "Diagram: Undo", None),
        Item("Redo", "Diagram: Redo", None),
        Separator,
        Item("Select All Tables", "Diagram: Select All Tables", None),
        Separator,
        Item("Align Left", "Diagram: Align Left", None),
        Item("Align Center", "Diagram: Align Center", None),
        Item("Align Right", "Diagram: Align Right", None),
        Item("Align Top", "Diagram: Align Top", None),
        Item("Align Middle", "Diagram: Align Middle", None),
        Item("Align Bottom", "Diagram: Align Bottom", None),
        Item("Distribute Horizontally", "Diagram: Distribute Horizontally", None),
        Item("Distribute Vertically", "Diagram: Distribute Vertically", None),
        Separator,
        Item(
            "Arrange by Relations (Top to Bottom)",
            "Diagram: Arrange by Relations (Top to Bottom)",
            None,
        ),
        Item(
            "Arrange by Relations (Left to Right)",
            "Diagram: Arrange by Relations (Left to Right)",
            None,
        ),
        Item("Auto Arrange", "Diagram: Auto Arrange", None),
        Separator,
        Item("Crow's Foot Notation", "Diagram: Crow's Foot Notation", None),
        Item("Show Keys Only", "Diagram: Show Keys Only", None),
        Item("Show All Columns", "Diagram: Show All Columns", None),
        Item("Minimap", "Diagram: Minimap", None),
        Separator,
        Item("Export as PNG…", "Diagram: Export as PNG…", None),
        Item("Export as PDF…", "Diagram: Export as PDF…", None),
        Item("Export as DBML…", "Diagram: Export as DBML…", None),
        Item("Data Dictionary…", "Diagram: Data Dictionary…", None),
        Item("Import DBML…", "Diagram: Import DBML…", None),
        Item("Import SQL DDL…", "Diagram: Import SQL DDL…", None),
        Separator,
        Item("New Table…", "Diagram: New Table…", None),
        Item("Generate DDL from Design…", "Diagram: Generate DDL from Design…", None),
        Item("Discard All Designs", "Diagram: Discard All Designs", None),
    ]),
    ("Tools", &[
        Item("Plugins…", "Plugins: Open Plugins Manager", None),
        Item("Agent Access (MCP Server)…", "Tools: Agent Access", None),
        Item("Engram Memory…", "Tools: Engram Memory", None),
        Item("Decrypt Exported File…", "Data: Decrypt Exported File", None),
        Item("Dev Toolbox", "Tools: Dev Toolbox", None),
        Item("New Terminal", "Tools: New Terminal", None),
        Item("New SSH Session…", "Tools: New SSH Session", None),
        Item("Browse Files over SSH…", "Tools: Browse Files over SSH", None),
        Separator,
        Item("Git: Fetch", "Git: Fetch", None),
        Item("Git: Pull", "Git: Pull", None),
        Item("Git: Push", "Git: Push", None),
        Item("Git: Commit", "Git: Commit", None),
        Item("Git: Open Graph", "Git: Open Graph", None),
        Item("Git: Create Pull Request…", "Git: Create Pull Request…", None),
        Item(
            "Git: Merge Selected Merge Requests…",
            "Git: Merge Selected Merge Requests…",
            None,
        ),
        Item(
            "Git: Close Selected Merge Requests…",
            "Git: Close Selected Merge Requests…",
            None,
        ),
        Item(
            "Git: Merge and Repair Merge Request",
            "Git: Merge and Repair Merge Request",
            None,
        ),
        Item("Git: Repair Host…", "Git: Repair Host", None),
        Item("Git: Stage Selected Lines", "Git: Stage Selected Lines", None),
        Item("Git: Unstage Selected Lines", "Git: Unstage Selected Lines", None),
        Item("Git: Discard Selected Lines…", "Git: Discard Selected Lines", None),
        Item("Git: Open Next Conflict", "Git: Open Next Conflict", None),
        Item("Git: Stash Changes…", "Git: Stash Changes…", None),
        Item("Git: Stash Staged Changes…", "Git: Stash Staged Changes…", None),
        Item("Git: Show Reflog", "Git: Show Reflog", None),
        Item("Git: Add Worktree…", "Git: Add Worktree…", None),
        Item("Git: Update Submodules", "Git: Update Submodules", None),
        Item(
            "Git: Cancel Network Operation",
            "Git: Cancel Network Operation",
            None,
        ),
        Item("Git: Toggle Blame", "Git: Toggle Blame", None),
        Item("Git: File History of Current File", "Git: File History of Current File", None),
        Item("Git: Interactive Rebase…", "Git: Interactive Rebase…", None),
        Item("Git: Toggle Syntax Highlighting in Diffs", "Git: Toggle Syntax Highlighting in Diffs", None),
        Item("Git: Toggle Changed-Word Highlighting", "Git: Toggle Changed-Word Highlighting", None),
        Separator,
        Item("New HTTP Request", "HTTP: New Request", None),
        Item("New WebSocket Request", "HTTP: New WebSocket Request", None),
        Item("New Server-Sent Events Request", "HTTP: New SSE Request", None),
        Item("Disconnect Stream", "HTTP: Disconnect Stream", None),
        Item("Send HTTP Request", "HTTP: Send Request", None),
        Item("Mock Server", "HTTP: Mock Server", None),
        Item("HTTP Client Settings…", "HTTP: Client Settings", None),
        Item("Manage Cookies…", "HTTP: Manage Cookies", None),
        Item("Import API Collection…", "HTTP: Import Collection", None),
        Item("Show HTTP Variables", "HTTP: Show Variables", None),
        Item("Clear HTTP Session Variables", "HTTP: Clear Session Variables", None),
        Item("Compare Last Two Responses", "HTTP: Compare Last Two Responses", None),
        Item("Get OAuth 2.0 Token", "HTTP: Get OAuth 2.0 Token", None),
        Item("Fetch GraphQL Schema", "HTTP: Fetch GraphQL Schema", None),
        Separator,
        Item("Install 'tabular' Command in PATH", "Shell Command: Install 'tabular' Command in PATH", None),
        Item("Uninstall 'tabular' Command from PATH", "Shell Command: Uninstall 'tabular' Command from PATH", None),
        Separator,
        Item("Open Logs Folder", "Tools: Open Logs Folder", None),
        Item("Copy Diagnostics", "Tools: Copy Diagnostics", None),
    ]),
    ("Help", &[
        Item("Welcome", "Help: Welcome", None),
        Item("Keyboard Shortcuts", "Help: Keyboard Shortcuts", Some(Action::ShowShortcuts)),
        Item("What's New", "Help: What's New", None),
        Item("User Guide", "Help: User Guide", None),
        Item("Documentation", "Help: Documentation", None),
        Item("Check for Updates", "Help: Check for Updates", None),
        Separator,
        Item("About Tabular", "Help: About Tabular", None),
    ]),
];

/// Perintah baru yang juga ditampilkan di command palette: `(judul, deskripsi)`.
/// Semua kunci perintah menu bar lalu palette (untuk membedakan perintah dari
/// nama objek database, dan untuk test).
pub(crate) fn command_keys() -> impl Iterator<Item = &'static str> {
    MENUS
        .iter()
        .flat_map(|(_, entries)| entries.iter())
        .filter_map(|e| match e {
            Item(_, key, _) => Some(*key),
            Separator => None,
        })
        .chain(PALETTE_COMMANDS.iter().map(|(key, _)| *key))
}

/// Kemampuan platform yang dibutuhkan sebuah perintah; `None` berarti jalan di mana saja.
/// Fitur yang hanya sebagian butuh proses (backup, audit, review PR lewat REST) tidak
/// disebut di sini: bagian yang tidak tersedia melapor sendiri.
fn command_capability(key: &str) -> Option<Capability> {
    Some(match key {
        "View: Toggle Terminal" | "Tools: New SSH Session" => Capability::Terminal,
        // Shell lokal.
        "Tools: New Terminal" => Capability::SpawnProcess,
        "Tools: Browse Files over SSH" => Capability::Sftp,
        "Tools: Agent Access" => Capability::McpServer,
        "HTTP: Mock Server" => Capability::LocalServer,
        "Project: Quick Test from Repository" => Capability::SpawnProcess,
        "Project: Set Up from Git Folder" => Capability::Git,
        "Help: Check for Updates" => Capability::SelfUpdate,
        // Daftar PR/MR lewat REST dan tampilan diff-nya tidak butuh program git.
        // Merge & Fix/Repair di iPad berjalan di repair host.
        "Git: Merge Requests Assigned to Me"
        | "Git: Merge Selected Merge Requests…"
        | "Git: Close Selected Merge Requests…"
        | "Git: Merge and Repair Merge Request"
        | "Git: Repair Host"
        | "Git: Toggle Syntax Highlighting in Diffs"
        | "Git: Toggle Changed-Word Highlighting" => return None,
        k if k.starts_with("Git: ") => Capability::Git,
        k if k.starts_with("Shell Command: ") => Capability::ShellCommand,
        _ => return None,
    })
}

fn command_available_on(key: &str, mobile: bool) -> bool {
    command_capability(key).is_none_or(|c| platform_caps::available(c, mobile))
}

/// Apakah perintah ini bisa dipakai di platform yang sedang berjalan.
pub(crate) fn command_available(key: &str) -> bool {
    command_available_on(key, MOBILE)
}

/// Entri menu yang tampil; separator di tepi atau berurutan dibuang.
fn visible_entries(entries: &'static [Entry], mobile: bool) -> Vec<&'static Entry> {
    let mut out: Vec<&'static Entry> = Vec::with_capacity(entries.len());
    for entry in entries {
        let keep = match entry {
            Item(_, key, _) => command_available_on(key, mobile),
            Separator => out.last().is_some_and(|e| matches!(e, Item(..))),
        };
        if keep {
            out.push(entry);
        }
    }
    if matches!(out.last(), Some(Separator)) {
        out.pop();
    }
    out
}

pub(crate) const PALETTE_COMMANDS: &[(&str, &str)] = &[
    (
        "Tabs: Reopen Closed Tab",
        "Reopen the most recently closed query tab",
    ),
    ("Tabs: Next Tab", "Activate the tab to the right"),
    ("Tabs: Previous Tab", "Activate the tab to the left"),
    (
        "Tabs: Switch to Last Used Tab",
        "Go back to the previously active tab (Ctrl+Tab)",
    ),
    (
        "View: Split Right",
        "Show an HTTP, diagram, Git, test, audit or file tab beside the active one",
    ),
    (
        "View: Close Split",
        "Close the right pane (its tab stays open)",
    ),
    (
        "View: Focus Other Pane",
        "Move keyboard focus to the other pane",
    ),
    ("View: Swap Panes", "Swap the tabs of the two panes"),
    (
        "Database: Import from DBeaver",
        "Add connections from DBeaver's data-sources.json (passwords are not imported)",
    ),
    (
        "Database: Import from DataGrip",
        "Add connections from DataGrip's dataSources.xml (passwords are not imported)",
    ),
    (
        "Database: Import from TablePlus",
        "Add connections from TablePlus's Connections.plist (passwords are not imported)",
    ),
    (
        "Database: Manage Profiles",
        "SSH and credential profiles shared by many connections",
    ),
    (
        "Database: New Connection",
        "Add a database or API connection",
    ),
    (
        "Database: Edit Connection",
        "Edit the active tab's connection",
    ),
    (
        "Database: Refresh Connection",
        "Reload databases and tables of the active connection",
    ),
    ("Database: Backup", "Back up the active database"),
    (
        "Database: Restore",
        "Restore a backup into the active database",
    ),
    (
        "Database: Copy Database",
        "Copy the active database to another connection",
    ),
    (
        "Redis: Pub/Sub Monitor",
        "Subscribe to Redis channels or patterns and watch messages live",
    ),
    (
        "Database: Schema Compare",
        "Compare two databases (tables, keys, indexes, views, routines, triggers) with forward and rollback scripts",
    ),
    (
        "Project: Database Diagram",
        "Open the diagram of the active database",
    ),
    (
        "Project: Integration Tests",
        "Open integration tests of the active project",
    ),
    (
        "Project: Quick Test from Repository",
        "Let AI read the project repository and propose a quick test",
    ),
    (
        "Project: Data Health",
        "Run read-only data checks that find broken data in the active project",
    ),
    (
        "Project: Security Audit",
        "Check this project's databases, REST API and source code for security and governance problems",
    ),
    (
        "Project: Active API Tests",
        "Allow and run active security tests (two accounts, rate limits, injection) on a non-Production environment",
    ),
    (
        "Project: Security Audit Schedule",
        "Run the Security Audit of the active project every day, rules only",
    ),
    (
        "Project: API Documentation",
        "Generate HTML, Markdown or PDF documentation from the project's API collection",
    ),
    (
        "Project: Migrations",
        "Show and apply the project's numbered SQL migrations",
    ),
    (
        "Database: New MongoDB Query",
        "Open a MongoDB query tab with a find template on the selected database",
    ),
    (
        "Project: Set Up from Git Folder",
        "Create connections and API folders from a repository",
    ),
    ("Diagram: Undo", "Undo the last diagram change"),
    ("Diagram: Redo", "Redo the last undone diagram change"),
    (
        "Diagram: Select All Tables",
        "Select every table in the diagram",
    ),
    (
        "Diagram: Align Left",
        "Align the selected tables to the left edge",
    ),
    (
        "Diagram: Align Center",
        "Align the centres of the selected tables horizontally",
    ),
    (
        "Diagram: Align Right",
        "Align the selected tables to the right edge",
    ),
    (
        "Diagram: Align Top",
        "Align the selected tables to the top edge",
    ),
    (
        "Diagram: Align Middle",
        "Align the middles of the selected tables vertically",
    ),
    (
        "Diagram: Align Bottom",
        "Align the selected tables to the bottom edge",
    ),
    (
        "Diagram: Distribute Horizontally",
        "Space the selected tables evenly from left to right",
    ),
    (
        "Diagram: Distribute Vertically",
        "Space the selected tables evenly from top to bottom",
    ),
    (
        "Diagram: Arrange by Relations (Top to Bottom)",
        "Lay out tables in layers that follow foreign keys, parents above children",
    ),
    (
        "Diagram: Arrange by Relations (Left to Right)",
        "Lay out tables in layers that follow foreign keys, parents left of children",
    ),
    (
        "Diagram: Auto Arrange",
        "Arrange all tables, then compact groups and resolve overlaps",
    ),
    (
        "Diagram: Crow's Foot Notation",
        "Show relation ends as crow's-foot cardinality symbols instead of dots",
    ),
    (
        "Diagram: Show Keys Only",
        "Show only primary and foreign key columns in the selected tables (or all tables)",
    ),
    (
        "Diagram: Show All Columns",
        "Show every column again in the selected tables (or all tables)",
    ),
    (
        "Diagram: Minimap",
        "Show or hide the overview map in the corner of the diagram (M)",
    ),
    (
        "Diagram: Export as PNG…",
        "Save the diagram as a PNG image (scaled down to fit 8192 px when very large)",
    ),
    (
        "Diagram: Export as PDF…",
        "Save the diagram as a one-page PDF on a light background",
    ),
    (
        "Diagram: Export as DBML…",
        "Save the tables and relations as DBML for dbdiagram.io",
    ),
    (
        "Diagram: New Table…",
        "Design a new table in the diagram; Generate DDL creates it in the database",
    ),
    (
        "Diagram: Generate DDL from Design…",
        "Open the CREATE/ALTER script and its rollback for the designed tables in new SQL tabs",
    ),
    (
        "Diagram: Discard All Designs",
        "Remove every table design from the diagram (new tables are removed; undo restores them)",
    ),
    (
        "Diagram: Data Dictionary…",
        "Save a schema document of the open diagram (tables, columns, relations, notes, business processes) as PDF, HTML or Markdown",
    ),
    (
        "Diagram: Import DBML…",
        "Add tables and relations from a DBML file (dbdiagram.io); existing tables keep their place",
    ),
    (
        "Diagram: Import SQL DDL…",
        "Add tables and foreign keys from CREATE TABLE / ALTER TABLE statements; the SQL is never run",
    ),
    (
        "Tools: Agent Access",
        "Control what AI agents may do through the MCP server",
    ),
    (
        "Tools: Engram Memory",
        "Connect the AI assistant to Engram and choose what Tabular records there",
    ),
    (
        "Shell Command: Install 'tabular' Command in PATH",
        "Run Tabular from a terminal: link the 'tabular' command into /opt/homebrew/bin, /usr/local/bin or ~/.local/bin",
    ),
    (
        "Shell Command: Uninstall 'tabular' Command from PATH",
        "Remove the 'tabular' command link created by Tabular",
    ),
    ("Tools: Open Logs Folder", "Show Tabular's log files"),
    (
        "Tools: Copy Diagnostics",
        "Copy an environment report for bug reports",
    ),
    ("View: Toggle Sidebar", "Show or hide the sidebar"),
    (
        "View: Toggle AI Assistant",
        "Show or hide the AI Assistant panel",
    ),
    (
        "View: Toggle Query History",
        "Show or hide the Query History panel on the right of the editor",
    ),
    ("View: Toggle Terminal", "Show or hide the terminal panel"),
    (
        "Tools: New Terminal",
        "Open a new terminal in the project's repository folder",
    ),
    (
        "Tools: New SSH Session",
        "Open a terminal on another machine with a saved SSH profile",
    ),
    (
        "Tools: Browse Files over SSH",
        "Browse, download, upload and edit files on the SSH host of the active connection",
    ),
    (
        "History: Harness History",
        "Turn the queries you run most often into documented query files, grouped by table",
    ),
    (
        "Git: Merge Requests Assigned to Me",
        "Open the Git sidebar with the pull and merge requests waiting for your review",
    ),
    (
        "History: Recommend Queries",
        "Ask the AI for useful queries from a table, the active project or the linked Git code",
    ),
    (
        "View: Toggle Auto-Hide Menu Bar",
        "Automatically hide the top menu bar until hovered",
    ),
    ("View: Toggle Status Bar", "Show or hide the status bar"),
    (
        "Grid: Toggle Select Mode",
        "Tap or drag to select several rows or cells in the result grid",
    ),
    (
        "View: Toggle Touch Key Row",
        "Tab, Esc, arrows and SQL symbols above the on-screen keyboard (iPhone, iPad)",
    ),
    (
        "View: Show All Activity Bar Items",
        "Show the activity bar items you hid (right-click the bar to hide)",
    ),
    (
        "View: Toggle Performance Overlay",
        "Show UI frame times against the 50 ms budget",
    ),
    (
        "View: Open Result in New Window",
        "Open the current result as a snapshot in its own window",
    ),
    (
        "View: Toggle Pin Result",
        "Keep the result that is showing when the query runs again, or unpin it",
    ),
    (
        "View: Move Tab to New Window",
        "Show the current HTTP, diagram, Git, test or file tab in its own window",
    ),
    ("Git: Fetch", "Fetch the current repository"),
    ("Git: Pull", "Pull the current branch"),
    ("Git: Push", "Push the current branch"),
    (
        "Git: Cancel Network Operation",
        "Stop every running fetch, pull, push or clone",
    ),
    (
        "Git: Toggle Blame",
        "Show who last changed each line of the file open in the File Viewer",
    ),
    (
        "Git: File History of Current File",
        "Commits that changed the current file, following renames",
    ),
    (
        "Git: Interactive Rebase…",
        "Reorder, squash, reword or drop the commits not yet on the upstream",
    ),
    (
        "Git: Toggle Syntax Highlighting in Diffs",
        "Turn syntax colours in Git, Git Graph and Merge Review diffs on or off",
    ),
    (
        "Git: Toggle Changed-Word Highlighting",
        "Turn marking of changed words inside changed diff lines on or off",
    ),
    (
        "Git: Commit",
        "Commit with the message typed in the Git sidebar",
    ),
    (
        "Git: Open Graph",
        "Open the Git Graph of the current repository",
    ),
    (
        "Git: Create Pull Request…",
        "Create a GitHub pull request or GitLab merge request from the current branch",
    ),
    (
        "Git: Merge Selected Merge Requests…",
        "Merge the requests selected in the Review list, one after another",
    ),
    (
        "Git: Merge and Repair Merge Request",
        "Merge the open request, pull its target branch, then let Claude Code fix the AI review's findings",
    ),
    (
        "Git: Repair Host",
        "Choose the SSH host and folder where Merge & Fix/Repair runs for the open request's repository",
    ),
    (
        "Git: Close Selected Merge Requests…",
        "Close the requests selected in the Review list without merging",
    ),
    (
        "Git: Stage Selected Lines",
        "Stage the lines selected in the open file diff",
    ),
    (
        "Git: Unstage Selected Lines",
        "Unstage the lines selected in the open staged diff",
    ),
    (
        "Git: Open Next Conflict",
        "Open the next conflicted file in the conflict editor",
    ),
    (
        "Git: Stash Changes…",
        "Stash all changes of the current repository",
    ),
    (
        "Git: Stash Staged Changes…",
        "Stash only the staged changes (git 2.35 or newer)",
    ),
    (
        "Git: Show Reflog",
        "Show the reflog of HEAD in the Git sidebar",
    ),
    (
        "Git: Add Worktree…",
        "Check out a branch in a second folder",
    ),
    (
        "Git: Update Submodules",
        "Initialize and update every submodule",
    ),
    (
        "Git: Discard Selected Lines",
        "Discard the lines selected in the open file diff (asks first)",
    ),
    (
        "Project: Home",
        "Overview of the active project: connections, repositories, tests, audit and data health",
    ),
    (
        "Tools: Dev Toolbox",
        "JWT, Base64, hash, UUID, timestamp, regex, JSON/YAML and cron tools, all offline",
    ),
    (
        "Project: Environments Matrix",
        "Compare the keys of the project environments and the .env files in its repositories",
    ),
    (
        "Database: Generate Test Data",
        "Fill tables with fake rows that respect types, unique keys and foreign keys, previewed as SQL first",
    ),
    (
        "Logs: Open Log File...",
        "Follow a log file: filter by level and text, jump from stack traces to code",
    ),
    (
        "Logs: Open as Log",
        "Follow the file open in the File Viewer as a log",
    ),
    (
        "Tools: Decode JWT",
        "Open the Dev Toolbox on the JWT decoder (header, payload, expiry, HMAC check)",
    ),
    (
        "Tools: Explain Cron Expression",
        "Open the Dev Toolbox on the cron explainer with the next run times",
    ),
    (
        "Project: Table Trail",
        "Endpoints, tests and code that use the table of the active tab",
    ),
    (
        "View: Match System Appearance",
        "Follow the system light or dark appearance",
    ),
    (
        "View: Toggle Liquid Glass",
        "Turn the translucent glass look on or off",
    ),
    (
        "View: Open Themes Folder",
        "Open the folder with custom theme JSON files",
    ),
    (
        "View: Reload Custom Theme",
        "Read the selected custom theme file again",
    ),
    ("Settings: Search", "Search all preferences by name"),
    ("Help: Welcome", "Open the Welcome tab"),
    (
        "Database: Add Sample Database",
        "Add a local SQLite database to explore",
    ),
    ("Help: What's New", "See what changed in this version"),
    ("Help: User Guide", "Open the guides that ship with Tabular"),
    ("View: Zoom In", "Make the interface larger"),
    ("View: Zoom Out", "Make the interface smaller"),
    ("View: Actual Size", "Reset the interface scale to 100%"),
    ("HTTP: New Request", "Open a new HTTP request tab"),
    (
        "HTTP: New WebSocket Request",
        "Open a new WebSocket request tab with a message log",
    ),
    (
        "HTTP: New SSE Request",
        "Open a new Server-Sent Events request tab with an event log",
    ),
    (
        "HTTP: Disconnect Stream",
        "Close the WebSocket or SSE connection of the active tab",
    ),
    (
        "HTTP: Send Request",
        "Send the request in the active HTTP tab",
    ),
    (
        "HTTP: Mock Server",
        "Serve the project's API collection as a local mock using saved examples",
    ),
    (
        "HTTP: Client Settings",
        "Timeout, proxy, redirects, TLS per host and cookies for HTTP requests",
    ),
    (
        "HTTP: Manage Cookies",
        "View and delete the cookies stored for each HTTP collection",
    ),
    (
        "HTTP: Show Variables",
        "Show session, environment and dynamic variables of the active HTTP tab",
    ),
    (
        "HTTP: Import Collection",
        "Import an OpenAPI, Swagger, Insomnia, HAR or Postman file as an HTTP collection",
    ),
    (
        "HTTP: Clear Session Variables",
        "Forget the session variables of the active HTTP tab's collection",
    ),
    (
        "HTTP: Compare Last Two Responses",
        "Compare the two newest responses of the active HTTP request",
    ),
    (
        "HTTP: Get OAuth 2.0 Token",
        "Sign in with the browser for the active request's OAuth 2.0 authorization code auth",
    ),
    (
        "HTTP: Fetch GraphQL Schema",
        "Run the introspection query for the active GraphQL request (autocomplete and Schema Explorer)",
    ),
    (
        "Tests: Run Suite",
        "Run the suite in the active integration test tab",
    ),
    (
        "Tests: Data Set",
        "Run the active integration test suite once per row of a CSV or JSON file",
    ),
    (
        "Tests: Set OpenAPI Contract",
        "Check the responses of the active test suite against an OpenAPI document",
    ),
    (
        "Tests: Run Load Test",
        "Run the load steps of the active test suite (never on Production)",
    ),
    (
        "View: Notifications",
        "Show the notifications of this session",
    ),
    (
        "View: Background Tasks",
        "Show running and finished background tasks",
    ),
    ("Help: Documentation", "Open the Tabular documentation"),
    (
        "Help: Check for Updates",
        "Look for a newer version of Tabular",
    ),
    ("Help: About Tabular", "Version and license information"),
];

const DOCS_URL: &str = "https://github.com/tabular-id/tabular#readme";

impl Tabular {
    /// Daftarkan database contoh (SQLite lokal) lalu muat ulang sidebar.
    pub(crate) fn add_sample_database(&mut self) {
        let Some(pool) = self.db_pool.clone() else {
            self.toasts
                .error("The local database is not available yet; try again in a moment.");
            return;
        };
        match crate::runtime::block_on(crate::sample_data::add_sample_connection(&pool)) {
            Some(Ok(id)) => {
                crate::sidebar_database::load_connections(self);
                self.maybe_auto_sync_connection(id);
                self.toasts
                    .success("Added \"Sample Database\" to your connections.");
            }
            Some(Err(e)) => self
                .toasts
                .error(format!("Could not create the sample database: {e}")),
            None => self.toasts.error("Could not create the sample database."),
        }
    }

    /// Koneksi dan database tujuan perintah menu Database: tab aktif dulu,
    /// lalu hasil yang sedang tampil.
    fn menu_target(&self) -> Option<(i64, String)> {
        let tab = self.query_tabs.get(self.active_tab_index);
        let conn_id = tab
            .and_then(|t| t.connection_id)
            .or(self.current_connection_id)?;
        let database = tab
            .and_then(|t| t.database_name.clone())
            .filter(|d| !d.is_empty())
            .or_else(|| {
                self.connections
                    .iter()
                    .find(|c| c.id == Some(conn_id))
                    .map(|c| c.database.clone())
            })
            .unwrap_or_default();
        Some((conn_id, database))
    }

    fn menu_target_or_hint(&mut self) -> Option<(i64, String)> {
        let target = self.menu_target();
        if target.is_none() {
            self.toasts.info(
                "Open a query tab on a connection first (or double-click a connection in the sidebar).",
            );
        }
        target
    }

    /// Auto-hide butuh pointer yang melayang di tepi atas; dengan jari menu tidak akan
    /// pernah muncul, jadi di mode sentuh preferensinya diabaikan.
    fn menu_bar_auto_hides(&self) -> bool {
        self.auto_hide_menu_bar && !super::device_profile::is_touch_first(self.ui_mode)
    }

    /// Gambar menu bar. Dipanggil sekali per frame dari `ui()`.
    pub(crate) fn render_app_menu_bar(&mut self, root_ui: &mut egui::Ui) {
        let mut chosen: Option<&'static str> = None;

        let ctx = root_ui.ctx().clone();

        // Ponsel lanskap dengan keyboard: sisa layar hanya cukup untuk tab dan editor.
        if super::device_profile::typing_only(&ctx) {
            return;
        }
        if crate::window_chrome::integrated_title_bar() {
            // macOS: baris menu sekaligus title bar, tempat traffic lights.
            self.render_integrated_header(root_ui, &ctx, &mut chosen);
        } else if !self.menu_bar_auto_hides() {
            egui::Panel::top("app_menu_bar")
                .resizable(false)
                .show(root_ui, |ui| {
                    if super::device_profile::collapsed_chrome(&ctx) {
                        ui.horizontal(|ui| {
                            crate::window_egui::project_ui::render_switcher(self, ui);
                            self.render_menu_bar_content(ui, true, &mut chosen);
                        });
                    } else {
                        self.render_menu_bar_content(ui, true, &mut chosen);
                    }
                });
        } else {
            let hover_pos = ctx.input(|i| i.pointer.hover_pos());
            let top = ctx.content_rect().top();
            // Alt/F10 milik shell saat terminal tersemat fokus.
            let alt_pressed = !self.terminal_focused()
                && ctx.input(|i| {
                    i.key_pressed(egui::Key::F10)
                        || (i.modifiers.alt && !i.modifiers.command && !i.modifiers.shift)
                });
            if alt_pressed {
                self.menu_bar_revealed = !self.menu_bar_revealed;
            }

            let any_popup_open = egui::Popup::is_any_open(&ctx);
            let in_trigger_zone = hover_pos.is_some_and(|p| p.y <= top + 6.0);
            let in_menu_bar_zone = hover_pos.is_some_and(|p| p.y <= top + 36.0);

            if in_trigger_zone {
                self.menu_bar_revealed = true;
            } else if self.menu_bar_revealed && !in_menu_bar_zone && !any_popup_open {
                self.menu_bar_revealed = false;
            }

            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !any_popup_open {
                self.menu_bar_revealed = false;
            }

            if self.menu_bar_revealed {
                egui::Area::new(egui::Id::new("app_menu_bar_overlay"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(ctx.content_rect().min)
                    .show(&ctx, |ui| {
                        let screen_width = ctx.content_rect().width();
                        let visuals = ui.visuals().clone();
                        egui::Frame::new()
                            .fill(visuals.panel_fill)
                            .stroke(egui::Stroke::new(
                                1.0,
                                visuals.widgets.noninteractive.bg_stroke.color,
                            ))
                            .shadow(visuals.window_shadow)
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.set_width(screen_width);
                                self.render_menu_bar_content(ui, true, &mut chosen);
                            });
                    });
            }
        }

        if let Some(command) = chosen {
            self.menu_bar_revealed = false;
            crate::editor::execute_command(self, command);
        }
    }

    /// Header terintegrasi macOS: baris menu setinggi
    /// [`crate::window_chrome::HEADER_HEIGHT`] yang menampung traffic lights.
    /// Baris ini tidak pernah hilang (tombol jendela butuh tempat); dengan
    /// auto-hide hanya item menunya yang disembunyikan sampai ditampilkan.
    fn render_integrated_header(
        &mut self,
        root_ui: &mut egui::Ui,
        ctx: &egui::Context,
        chosen: &mut Option<&'static str>,
    ) {
        use crate::window_chrome;

        let height = window_chrome::header_height(ctx);
        if self.menu_bar_auto_hides() {
            // Option polos tidak dipakai di macOS: tombol itu terus dipakai
            // di editor (lompat kata, karakter khusus). F10 membuka/menutup.
            let keyboard_id = egui::Id::new("app_menu_header_revealed_by_keyboard");
            let state = HeaderReveal {
                revealed: self.menu_bar_revealed,
                by_keyboard: ctx.data(|d| d.get_temp(keyboard_id).unwrap_or(false)),
            };
            let popup_open = egui::Popup::is_any_open(ctx);
            let input = ctx.input(|i| RevealInput {
                f10_pressed: i.key_pressed(egui::Key::F10),
                escape_pressed: i.key_pressed(egui::Key::Escape),
                pointer_in_header: i.pointer.hover_pos().is_some_and(|p| p.y <= height + 4.0),
                popup_open,
            });
            let state = state.next(input);
            self.menu_bar_revealed = state.revealed;
            ctx.data_mut(|d| d.insert_temp(keyboard_id, state.by_keyboard));
        }
        let show_menus = header_shows_menus(self.menu_bar_auto_hides(), self.menu_bar_revealed);

        const SIDE_MARGIN: i8 = 8;
        let panel_fill = ctx.global_style().visuals.panel_fill;
        let frame = egui::Frame::side_top_panel(&ctx.global_style())
            .fill(super::style::chrome_fill(ctx, panel_fill))
            .inner_margin(egui::Margin::symmetric(SIDE_MARGIN, 0));
        egui::Panel::top("app_menu_bar")
            .exact_size(height)
            .resizable(false)
            .frame(frame)
            .show(root_ui, |ui| {
                // Area drag didaftarkan lebih dulu supaya klik pada menu dan
                // tombol tetap milik widget tersebut.
                let mut drag_rect = ui.max_rect();
                drag_rect.min.x -= f32::from(SIDE_MARGIN);
                drag_rect.max.x += f32::from(SIDE_MARGIN);
                window_chrome::drag_area(ui, drag_rect);
                let inset = window_chrome::traffic_light_inset(ctx) - f32::from(SIDE_MARGIN);
                flat_header_buttons(ui);
                let metrics =
                    crate::window_egui::device_profile::DeviceUiMetrics::compute(ctx, self.ui_mode);
                // Pojok kanan: avatar akun / gear, lalu Diagram, Integration
                // Testing dan Security Audit. Sisanya untuk switcher project dan menu.
                let full = ui.max_rect();
                // Avatar + tiga tombol alat (lebar tombol + jarak antar-widget).
                let account_width = if metrics.is_touch {
                    46.0 + 3.0 * 46.0
                } else {
                    32.0 + 3.0 * 30.0
                };
                let (left_rect, right_rect) =
                    full.split_left_right_at_x(full.right() - account_width);
                let mut right = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                self.render_account_button(&mut right, &metrics);
                self.render_project_tool_buttons(&mut right, &metrics);
                let mut left = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                left.add_space(inset.max(0.0));
                // Pojok kiri, tepat setelah traffic lights: project + environment.
                crate::window_egui::project_ui::render_switcher(self, &mut left);
                left.add_space(6.0);
                self.render_menu_bar_content(&mut left, show_menus, chosen);
            });
    }

    /// Render isi baris menu beserta tombol pin/auto-hide di sebelah kanan.
    /// `show_menus = false` tidak menampilkan apa pun (auto-hide). Pin/auto-hide
    /// diatur lewat View > Toggle Auto-Hide Menu Bar.
    fn render_menu_bar_content(
        &self,
        ui: &mut egui::Ui,
        show_menus: bool,
        chosen: &mut Option<&'static str>,
    ) {
        egui::MenuBar::new().ui(ui, |ui| {
            let menus: &[(&str, &[Entry])] = if show_menus { MENUS } else { &[] };
            // Jendela sempit (Split View, Slide Over): satu tombol dengan menu bertingkat.
            let collapsed = super::device_profile::collapsed_chrome(ui.ctx());
            if collapsed && !menus.is_empty() {
                let title = format!("{} Menu", egui_icons::icons::ICON_MENU.codepoint);
                ui.menu_button(title, |ui| {
                    for (title, entries) in menus {
                        ui.menu_button(*title, |ui| self.render_menu_entries(ui, entries, chosen));
                    }
                });
                return;
            }
            for (title, entries) in menus {
                ui.menu_button(*title, |ui| self.render_menu_entries(ui, entries, chosen));
            }
        });
    }

    fn render_menu_entries(
        &self,
        ui: &mut egui::Ui,
        entries: &'static [Entry],
        chosen: &mut Option<&'static str>,
    ) {
        let mut list = |ui: &mut egui::Ui| {
            ui.set_min_width(220.0);
            for entry in visible_entries(entries, MOBILE) {
                match entry {
                    Separator => {
                        ui.separator();
                    }
                    Item(label, command, shortcut) => {
                        let mut button = egui::Button::new(*label);
                        if let Some(action) = shortcut {
                            button = button.shortcut_text(self.keymap.label(*action));
                        }
                        if ui.add(button).clicked() {
                            *chosen = Some(command);
                            ui.close();
                        }
                    }
                }
            }
        };
        if super::device_profile::touch_first(ui.ctx()) {
            // Baris setinggi jari membuat menu panjang melewati tepi layar iPad.
            let max_height = (ui.ctx().content_rect().height() - 120.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(max_height)
                .show(ui, list);
        } else {
            list(ui);
        }
    }
}

/// Tombol di header tampil datar (tanpa latar/garis saat diam), seperti
/// grup kanan tab bar, supaya menyatu dengan title bar.
fn flat_header_buttons(ui: &mut egui::Ui) {
    let widgets = &mut ui.style_mut().visuals.widgets;
    widgets.inactive.bg_fill = egui::Color32::TRANSPARENT;
    widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    widgets.inactive.bg_stroke = egui::Stroke::NONE;
    for w in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        w.corner_radius = egui::CornerRadius::same(5);
    }
}

/// Masukan satu frame untuk [`HeaderReveal::next`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct RevealInput {
    pub f10_pressed: bool,
    pub escape_pressed: bool,
    /// Pointer berada di baris header (bukan di luar jendela atau di bawahnya).
    pub pointer_in_header: bool,
    /// Ada popup (mis. menu File) yang terbuka.
    pub popup_open: bool,
}

/// Status tampil item menu di header macOS saat auto-hide aktif.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeaderReveal {
    pub revealed: bool,
    /// Dibuka lewat F10: tetap tampil sampai Esc, F10 lagi, atau perintah
    /// dipilih, walau pointer berada di tempat lain.
    pub by_keyboard: bool,
}

impl HeaderReveal {
    pub(crate) fn next(self, input: RevealInput) -> Self {
        let hidden = Self::default();
        let by_keyboard = self.revealed && self.by_keyboard;
        if input.f10_pressed {
            return if self.revealed {
                hidden
            } else {
                Self {
                    revealed: true,
                    by_keyboard: true,
                }
            };
        }
        if input.escape_pressed && !input.popup_open {
            return hidden;
        }
        if input.pointer_in_header || input.popup_open || by_keyboard {
            return Self {
                revealed: input.pointer_in_header || self.revealed,
                by_keyboard,
            };
        }
        hidden
    }
}

/// Item menu tampil di header bila menu bar dipin, atau sedang ditampilkan
/// saat auto-hide aktif.
pub(crate) fn header_shows_menus(auto_hide: bool, revealed: bool) -> bool {
    !auto_hide || revealed
}

/// Jalankan perintah yang tidak dikenal eksekutor palette lama. `true` bila
/// perintah dikenali.
/// Tab baru berisi template find pada koneksi/database MongoDB yang dipilih.
/// Koleksi diambil dari tab koleksi aktif ("Collection: db.nama"), bila ada.
fn new_mongo_query(t: &mut Tabular) {
    let target = t.menu_target().filter(|(id, db)| {
        !db.trim().is_empty()
            && t.connections.iter().any(|c| {
                c.id == Some(*id)
                    && c.connection_type == crate::models::enums::DatabaseType::MongoDB
            })
    });
    let Some((conn_id, database)) = target else {
        t.toasts
            .info("Select a MongoDB database in the sidebar first");
        return;
    };
    let collection = t
        .query_tabs
        .get(t.active_tab_index)
        .and_then(|tab| tab.title.strip_prefix(&format!("Collection: {database}.")))
        .map(str::to_string)
        .unwrap_or_else(|| "collection".to_string());
    crate::editor::create_new_tab_with_connection_and_database(
        t,
        format!("MongoDB: {database}"),
        super::mongo_sample_jobs::mongo_query_template(&collection),
        Some(conn_id),
        Some(database),
    );
}

pub(crate) fn run_extra_command(t: &mut Tabular, key: &str) -> bool {
    match key {
        "Tabs: Reopen Closed Tab" => crate::editor::reopen_closed_tab(t),
        "Tabs: Next Tab" => crate::editor::cycle_tab(t, true),
        "Tabs: Previous Tab" => crate::editor::cycle_tab(t, false),
        "Tabs: Switch to Last Used Tab" => crate::editor::switch_to_previous_tab(t),
        "View: Split Right" => super::split_view::split_right(t),
        "View: Close Split" => super::split_view::close_split(t),
        "View: Focus Other Pane" => super::split_view::focus_other_pane(t),
        "View: Swap Panes" => {
            if t.split.is_none() {
                t.toasts.info("There is no split view to swap");
            } else if !super::split_view::swap_panes(t) {
                t.toasts
                    .error("The SQL editor can only be shown in the main pane");
            }
        }
        "Database: Import from DBeaver" => {
            #[cfg(not(target_os = "ios"))]
            t.import_connections(super::connection_mgr::ImportSource::DBeaver);
        }
        "Database: Import from DataGrip" => {
            #[cfg(not(target_os = "ios"))]
            t.import_connections(super::connection_mgr::ImportSource::DataGrip);
        }
        "Database: Import from TablePlus" => {
            #[cfg(not(target_os = "ios"))]
            t.import_connections(super::connection_mgr::ImportSource::TablePlus);
        }
        "Database: Manage Profiles" => super::profiles_ui::open_window(t),
        "Database: New MongoDB Query" => new_mongo_query(t),
        "Redis: Pub/Sub Monitor" => {
            let target = t.menu_target().filter(|(conn_id, _)| {
                t.connections.iter().any(|c| {
                    c.id == Some(*conn_id)
                        && matches!(c.connection_type, crate::models::enums::DatabaseType::Redis)
                })
            });
            match target {
                Some((conn_id, _)) => {
                    // Keyspace dari Redis browser tab aktif bila ada.
                    let keyspace = t
                        .query_tabs
                        .get(t.active_tab_index)
                        .and_then(|tab| tab.redis_browser_state.as_ref())
                        .map(|s| s.keyspace_label.clone())
                        .unwrap_or_default();
                    super::redis_pubsub_ui::open_tab(t, conn_id, keyspace);
                }
                None => {
                    t.toasts.info("Select a Redis connection first");
                }
            }
        }
        "Query: Stop Fetching" => {
            t.stop_active_tab_jobs();
        }
        "Query: Run Statement at Cursor" => crate::editor::run_statement_at_cursor(t),
        "Query: Run All" => crate::editor::run_all(t),
        "Query: Run Without Row Limit" => crate::editor::run_without_row_limit(t),
        "View: Toggle Pin Result" => super::result_tabs::toggle_pin_shown(t),
        "Database: New Connection" => {
            t.new_connection.folder = Some("Default".to_string());
            t.show_add_connection = true;
        }
        "Database: Edit Connection" => {
            if let Some((conn_id, _)) = t.menu_target_or_hint() {
                crate::sidebar_database::start_edit_connection(t, conn_id);
            }
        }
        "Database: Refresh Connection" => {
            if let Some((conn_id, _)) = t.menu_target_or_hint() {
                t.refresh_connection(conn_id);
            }
        }
        "Database: Backup" => {
            if let Some((conn_id, db)) = t.menu_target_or_hint() {
                t.show_backup_dialog = true;
                t.backup_state = Some(crate::dialog_backup_restore::BackupDialogState::new(
                    conn_id,
                    db,
                    &t.connections,
                ));
            }
        }
        "Database: Restore" => {
            if let Some((conn_id, db)) = t.menu_target_or_hint() {
                t.show_restore_dialog = true;
                t.restore_state = Some(crate::dialog_backup_restore::RestoreDialogState::new(
                    conn_id,
                    db,
                    &t.connections,
                ));
            }
        }
        "Database: Copy Database" => {
            if let Some((conn_id, db)) = t.menu_target_or_hint() {
                t.show_copy_database_dialog = true;
                t.copy_database_state =
                    Some(crate::dialog_copy_database::CopyDatabaseDialogState::new(
                        conn_id,
                        db,
                        &t.connections,
                    ));
            }
        }
        // "Database: Schema Diff" = kunci lama, tetap ditangani untuk keymap tersimpan.
        "Database: Schema Compare" | "Database: Schema Diff" => {
            let source = t
                .menu_target()
                .map(|(conn_id, db)| (conn_id, Some(db).filter(|d| !d.trim().is_empty())));
            crate::window_egui::schema_compare_ui::open_schema_compare_tab(t, source);
        }
        "Project: Database Diagram" => {
            if let Some((conn_id, db)) = t.menu_target_or_hint() {
                t.open_database_diagram(conn_id, db);
            }
        }
        "Project: Integration Tests" => {
            super::integration_test_ui::open_for_active_project(t);
        }
        "Project: Quick Test from Repository" => {
            super::integration_test_ui::open_quick_from_repo(t);
        }
        "Project: Data Health" => {
            if let Some(ctx) = t.egui_ctx.clone() {
                super::data_health_ui::open_for_active_project(t, &ctx);
            }
        }
        "Project: Security Audit" => {
            if let Some(ctx) = t.egui_ctx.clone() {
                super::security_audit_ui::open_for_active_project(t, &ctx);
            }
        }
        "Project: Active API Tests" => {
            // Bagian Active API ada di setup tab Security Audit.
            if let Some(ctx) = t.egui_ctx.clone() {
                super::security_audit_ui::open_for_active_project(t, &ctx);
            }
        }
        "Project: Security Audit Schedule" => {
            if let Some(ctx) = t.egui_ctx.clone() {
                super::security_audit_ui::open_schedule_for_active_project(t, &ctx);
            }
        }
        "Project: Set Up from Git Folder" => {
            super::repo_setup_jobs::pick_and_start(t);
        }
        "Project: Migrations" => super::migrations_ui::open_migrations_tab(t),
        "Tools: Agent Access" => {
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            t.open_agent_access();
        }
        "HTTP: Manage Cookies" => {
            super::http_cookies_ui::open(t, None);
        }
        "HTTP: Import Collection" => {
            super::http_import_ui::request_pick(t, super::http_import_ui::PickKind::Any);
        }
        "HTTP: Show Variables" => {
            let idx = super::split_view::focused_tab_index(t);
            match t
                .query_tabs
                .get_mut(idx)
                .and_then(|tab| tab.http_client_state.as_mut())
            {
                Some(state) => state.open_vars_popover = true,
                None => t.toasts.error("Open an HTTP request tab first"),
            }
        }
        "HTTP: Compare Last Two Responses" => super::http_diff_ui::compare_last_two(t),
        "HTTP: Get OAuth 2.0 Token" => super::http_oauth_jobs::get_token_command(t),
        "HTTP: Fetch GraphQL Schema" => super::graphql_ui::fetch_schema_command(t),
        "HTTP: Clear Session Variables" => {
            let idx = super::split_view::focused_tab_index(t);
            let scope = t
                .query_tabs
                .get(idx)
                .and_then(|tab| tab.http_client_state.as_ref())
                .map(|s| s.vars_scope.clone());
            match scope {
                Some(scope) => {
                    t.http_runtime_vars.clear(&scope);
                    t.toasts.success("Session variables cleared");
                }
                None => t.toasts.error("Open an HTTP request tab first"),
            }
        }
        "HTTP: Client Settings" => {
            t.settings_active_pref_tab = super::PrefTab::HttpClient;
            t.show_settings_window = true;
        }
        "Tools: Engram Memory" => {
            t.settings_active_pref_tab = super::PrefTab::AiAssistant;
            t.show_settings_window = true;
        }
        "Shell Command: Install 'tabular' Command in PATH" => {
            super::shell_command_ui::start_install(t);
        }
        "Shell Command: Uninstall 'tabular' Command from PATH" => {
            super::shell_command_ui::start_uninstall(t);
        }
        "Tools: Open Logs Folder" => {
            let dir = crate::app_logging::logs_dir();
            let _ = std::fs::create_dir_all(&dir);
            if let Err(e) = crate::url_opener::open_url(&dir.to_string_lossy()) {
                t.toasts
                    .error(format!("Cannot open {}: {}", dir.display(), e));
            }
        }
        "Tools: Copy Diagnostics" => {
            t.pending_clipboard_text = Some(crate::app_logging::diagnostics_report());
            t.toasts.success(
                "Diagnostics copied. Review it before sharing — recent log lines are included.",
            );
        }
        "View: Toggle Sidebar" => {
            t.sidebar_visible = !t.sidebar_visible;
            t.prefs_dirty = true;
        }
        "View: Toggle Status Bar" => {
            t.show_status_bar = !t.show_status_bar;
            t.prefs_dirty = true;
        }
        "View: Notifications" => super::status_bar::toggle_notification_center(t),
        "View: Background Tasks" => t.show_tasks_popup = !t.show_tasks_popup,
        "Git: Fetch" | "Git: Pull" | "Git: Push" | "Git: Commit" | "Git: Open Graph" => {
            let needs_status = matches!(key, "Git: Push" | "Git: Commit");
            match super::git_jobs::command_target(t, needs_status) {
                Ok(repo) => match key {
                    "Git: Fetch" => super::git_jobs::fetch(t, &repo),
                    "Git: Pull" => super::git_jobs::pull(t, &repo),
                    "Git: Push" => super::git_jobs::push(t, &repo),
                    "Git: Commit" => super::git_jobs::commit(t, &repo),
                    _ => super::git_graph_jobs::open_graph(t, &repo),
                },
                Err(e) => t.toasts.error(e),
            }
        }
        "Git: Toggle Syntax Highlighting in Diffs" | "Git: Toggle Changed-Word Highlighting" => {
            let s = &mut t.git.store.settings;
            let (flag, what) = if key == "Git: Toggle Syntax Highlighting in Diffs" {
                (&mut s.diff_syntax, "Syntax highlighting in diffs")
            } else {
                (&mut s.diff_words, "Changed-word highlighting")
            };
            *flag = !*flag;
            let state = if *flag { "on" } else { "off" };
            // Tes unit tidak boleh menulis git_repos.json milik pengguna.
            let saved = if cfg!(test) {
                Ok(())
            } else {
                t.git.save_store()
            };
            match saved {
                Ok(()) => t.toasts.info(format!("{what} {state}")),
                Err(e) => {
                    // Simpan gagal: kembalikan nilai lama supaya tidak tampak tersimpan.
                    let s = &mut t.git.store.settings;
                    if key == "Git: Toggle Syntax Highlighting in Diffs" {
                        s.diff_syntax = !s.diff_syntax;
                    } else {
                        s.diff_words = !s.diff_words;
                    }
                    t.toasts.error(e);
                }
            }
        }
        "Git: Toggle Blame" => {
            let idx = super::split_view::focused_tab_index(t);
            match t
                .query_tabs
                .get_mut(idx)
                .and_then(|tab| tab.file_viewer_state.as_mut())
                .filter(|st| st.blame_supported())
            {
                Some(st) if st.is_modified() && st.blame.is_none() => {
                    t.toasts.info("Save first to see blame");
                }
                Some(st) => super::file_viewer_ui::toggle_blame(st),
                None => t
                    .toasts
                    .error("Open a source file in the File Viewer first"),
            }
        }
        "Git: Interactive Rebase…" => match super::git_jobs::command_target(t, true) {
            Ok(repo) => {
                let upstream = t
                    .git
                    .ui(&repo)
                    .and_then(|u| u.status.as_ref())
                    .and_then(|s| s.upstream.clone());
                if upstream.is_some() {
                    super::git_jobs::open_rebase(t, &repo, "@{upstream}".to_string());
                } else {
                    t.toasts.error(
                        "Right-click a commit in Git Graph and choose Interactive Rebase from Here",
                    );
                }
            }
            Err(e) => t.toasts.error(e),
        },
        "Git: File History of Current File" => {
            let idx = super::split_view::focused_tab_index(t);
            let tab = t.query_tabs.get(idx);
            let file = tab
                .and_then(|tab| tab.file_viewer_state.as_ref())
                .map(|st| st.path.clone());
            let diff = tab
                .and_then(|tab| tab.git_state.as_ref())
                .and_then(|s| match &s.view {
                    super::git_jobs::GitView::FileDiff { repo, path, .. }
                    | super::git_jobs::GitView::Conflict { repo, path, .. }
                    | super::git_jobs::GitView::FileHistory { repo, path } => {
                        Some((repo.clone(), path.clone()))
                    }
                    super::git_jobs::GitView::RangeDiff { repo, change, .. } => {
                        Some((repo.clone(), change.path.clone()))
                    }
                    _ => None,
                });
            match (file, diff) {
                (Some(file), _) => super::git_jobs::open_file_history_for_file(t, file),
                (None, Some((repo, path))) => super::git_jobs::open_file_history(t, repo, path),
                (None, None) => t
                    .toasts
                    .error("Open a file in the File Viewer or a Git diff first"),
            }
        }
        "Git: Create Pull Request…" => match super::git_jobs::command_target(t, true) {
            Ok(repo) => {
                let branch = t
                    .git
                    .ui(&repo)
                    .and_then(|u| u.status.as_ref())
                    .and_then(|s| s.branch.clone());
                match branch {
                    Some(b) => super::git_review_create::open_create_pr(t, &repo, &b),
                    None => t.toasts.error("Check out a branch first"),
                }
            }
            Err(e) => t.toasts.error(e),
        },
        "Git: Merge Selected Merge Requests…" => {
            super::git_review_bulk::ask_selected(t, crate::git::review::bulk::BulkKind::Merge)
        }
        "Git: Close Selected Merge Requests…" => {
            super::git_review_bulk::ask_selected(t, crate::git::review::bulk::BulkKind::Close)
        }
        "Git: Merge and Repair Merge Request" => super::git_review_repair::command(t),
        "Git: Repair Host" => super::git_repair_host::command(t),
        "Git: Cancel Network Operation" => {
            let n = super::git_jobs::cancel_network_ops(t);
            if n == 0 {
                t.toasts.info("No fetch, pull, push or clone is running");
            } else {
                t.toasts.info(format!("Cancelling {n} git operation(s)"));
            }
        }
        "Git: Stash Changes…"
        | "Git: Stash Staged Changes…"
        | "Git: Show Reflog"
        | "Git: Add Worktree…"
        | "Git: Update Submodules" => {
            // Semua perintah ini memakai repo aktif; stash butuh status untuk daftar file
            let needs_status = matches!(key, "Git: Stash Changes…" | "Git: Stash Staged Changes…");
            match super::git_jobs::command_target(t, needs_status) {
                Ok(repo) => match key {
                    "Git: Stash Changes…" => super::git_extras_ui::stash_push_dialog(
                        t,
                        &repo,
                        super::git_extras_ui::StashPreset::All,
                    ),
                    "Git: Stash Staged Changes…" => super::git_extras_ui::stash_push_dialog(
                        t,
                        &repo,
                        super::git_extras_ui::StashPreset::Staged,
                    ),
                    "Git: Show Reflog" => super::git_extras_ui::show_reflog(t, &repo),
                    "Git: Add Worktree…" => super::git_extras_ui::add_worktree_dialog(t, &repo),
                    _ => super::git_extras_ui::update_submodules(t, &repo, true),
                },
                Err(e) => t.toasts.error(e),
            }
        }
        "Git: Open Next Conflict" => {
            if let Err(e) = super::git_jobs::open_next_conflict_command(t) {
                t.toasts.error(e);
            }
        }
        "Git: Stage Selected Lines"
        | "Git: Unstage Selected Lines"
        | "Git: Discard Selected Lines" => {
            let op = match key {
                "Git: Stage Selected Lines" => crate::git::ops::PartialOp::Stage,
                "Git: Unstage Selected Lines" => crate::git::ops::PartialOp::Unstage,
                _ => crate::git::ops::PartialOp::Discard,
            };
            if let Err(e) = super::git_jobs::run_partial_command(t, op) {
                t.toasts.error(e);
            }
        }
        "HTTP: New Request" => {
            crate::editor::create_new_http_tab(t, "New Request".to_string(), None);
        }
        "HTTP: New WebSocket Request" => {
            super::http_stream_ui::new_stream_tab(t, crate::models::structs::RequestKind::WebSocket)
        }
        "HTTP: New SSE Request" => {
            super::http_stream_ui::new_stream_tab(t, crate::models::structs::RequestKind::Sse)
        }
        "HTTP: Disconnect Stream" => super::http_stream_ui::disconnect_command(t),
        "HTTP: Send Request" => {
            let idx = super::split_view::focused_tab_index(t);
            let net = t.http_net.clone();
            match t
                .query_tabs
                .get_mut(idx)
                .and_then(|tab| tab.http_client_state.as_mut())
            {
                Some(state) if crate::http_client::can_send(state) => {
                    crate::http_client::trigger_send(state, &net)
                }
                Some(state) if state.is_loading => {
                    t.toasts.info("The request is already being sent")
                }
                Some(_) => t.toasts.error("Enter a URL before sending the request"),
                None => t.toasts.error("Open an HTTP request tab first"),
            }
        }
        "Project: Home" => super::project_home_ui::open_for_active_project(t),
        "Project: Environments Matrix" => super::env_matrix_ui::open_for_active_project(t),
        "Database: Generate Test Data" => {
            if let Some((conn_id, database)) = t.menu_target_or_hint() {
                super::test_data_ui::open(t, conn_id, Some(database), None);
            }
        }
        "Project: API Documentation" => super::api_docs_ui::open(t, None),
        "Tools: Dev Toolbox" => super::dev_toolbox_ui::open(t, None),
        "Logs: Open Log File..." => super::log_viewer_ui::open_dialog(t),
        "Logs: Open as Log" => super::log_viewer_ui::open_active_file_as_log(t),
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        "HTTP: Mock Server" => super::mock_server_ui::open_for_active_project(t),
        #[cfg(any(target_os = "ios", target_os = "android"))]
        "HTTP: Mock Server" => t
            .toasts
            .info("The mock server is available in the desktop app"),
        "View: Toggle Terminal" => super::terminal_ui::toggle(t),
        "Tools: New Terminal" => super::terminal_ui::new_session(t),
        "Tools: New SSH Session" => super::ssh_ui::open_picker(t),
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        "Tools: Browse Files over SSH" => super::sftp_ui::open_for_active(t),
        #[cfg(any(target_os = "ios", target_os = "android"))]
        "Tools: Browse Files over SSH" => t
            .toasts
            .info("Browsing files over SSH is available in the desktop app"),
        "Tools: Decode JWT" => {
            super::dev_toolbox_ui::open(t, Some(super::dev_toolbox_ui::Tool::Jwt))
        }
        "Tools: Explain Cron Expression" => {
            super::dev_toolbox_ui::open(t, Some(super::dev_toolbox_ui::Tool::Cron))
        }
        // `ui_scale::tick` menerapkan nilai baru ke egui di frame berikutnya.
        "Help: What's New" => super::welcome_ui::open_guide(t, &crate::in_app_docs::WHATS_NEW),
        "Help: Welcome" => super::welcome_ui::open_welcome(t),
        "Database: Add Sample Database" => t.add_sample_database(),
        "Help: User Guide" => super::welcome_ui::open_guide(t, &crate::in_app_docs::USER_GUIDE),
        "Settings: Search" => {
            t.show_settings_window = true;
            t.settings_search_focus = true;
        }
        "View: Zoom In" => {
            t.ui_scale = super::ui_scale::step_ui_scale(t.ui_scale, 1);
            t.prefs_dirty = true;
        }
        "View: Zoom Out" => {
            t.ui_scale = super::ui_scale::step_ui_scale(t.ui_scale, -1);
            t.prefs_dirty = true;
        }
        "View: Actual Size" => {
            t.ui_scale = 1.0;
            t.prefs_dirty = true;
        }
        "View: Match System Appearance" => {
            // Tema diterapkan oleh `sync_system_theme` + `apply_theme` di frame berikutnya.
            t.follow_system_theme = !t.follow_system_theme;
            t.prefs_dirty = true;
        }
        "View: Open Themes Folder" => super::user_theme_ui::open_folder(t),
        "View: Reload Custom Theme" => super::user_theme_ui::reload(t),
        "View: Toggle Performance Overlay" => super::perf_overlay::toggle(t),
        "View: Open Result in New Window" => super::result_windows::open_active(t),
        "View: Move Tab to New Window" => super::tab_windows::move_active_to_window(t),
        "View: Show All Activity Bar Items" => {
            if !t.hidden_activity_items.is_empty() {
                t.hidden_activity_items.clear();
                t.prefs_dirty = true;
            }
        }
        "Grid: Toggle Select Mode" => {
            t.grid_select_mode = !t.grid_select_mode;
        }
        "View: Toggle Touch Key Row" => {
            t.touch_key_row = !t.touch_key_row;
            t.prefs_dirty = true;
            t.toasts.info(if t.touch_key_row {
                "The key row is shown above the on-screen keyboard."
            } else {
                "The key row above the on-screen keyboard is hidden."
            });
        }
        "View: Toggle Liquid Glass" => {
            // Diterapkan `window_chrome::sync_glass` + `apply_theme` di frame berikutnya.
            t.liquid_glass = !t.liquid_glass;
            t.prefs_dirty = true;
        }
        "Project: Table Trail" => super::trail_ui::open_for_active_tab(t),
        "Tests: Run Suite" => {
            if let Err(e) = super::integration_test_ui::run_active_suite(t) {
                t.toasts.error(e);
            }
        }
        "Tests: Data Set" => {
            if let Err(e) = super::integration_test_ui::open_data_window(t) {
                t.toasts.error(e);
            }
        }
        "Tests: Set OpenAPI Contract" => {
            if let Err(e) = super::integration_test_ui::open_contract_window(t) {
                t.toasts.error(e);
            }
        }
        "Tests: Run Load Test" => {
            if let Err(e) = super::integration_test_ui::run_active_load(t) {
                t.toasts.error(e);
            }
        }
        "View: Toggle Auto-Hide Menu Bar" => {
            t.auto_hide_menu_bar = !t.auto_hide_menu_bar;
            t.prefs_dirty = true;
            if t.auto_hide_menu_bar {
                if crate::window_chrome::integrated_title_bar() {
                    t.toasts.info(
                        "Menu items are now set to auto-hide. Hover over the title bar to reveal them.",
                    );
                } else {
                    t.toasts.info(
                        "Menu bar is now set to auto-hide. Move cursor to the top edge to reveal it.",
                    );
                }
            } else {
                t.menu_bar_revealed = false;
                t.toasts.info("Menu bar is now pinned.");
            }
        }
        "View: Toggle AI Assistant" => {
            t.show_ai_panel = !t.show_ai_panel;
        }
        "View: Toggle Query History" => {
            super::history_panel::toggle(t);
        }
        "History: Harness History" => {
            super::history_harness_ui::open(t);
        }
        "Git: Merge Requests Assigned to Me" => {
            t.selected_menu = "Git".to_string();
            t.sidebar_visible = true;
            for u in t.git.repo_ui.values_mut() {
                u.sub = super::git_jobs::GitSubMenu::Review;
                u.mrs_mine = true;
            }
            super::git_jobs::load_mrs(t, None);
        }
        "History: Recommend Queries" => {
            let target = t.menu_target();
            super::history_harness_ui::open_recommend(
                t,
                target.as_ref().map(|(id, _)| *id),
                target.map(|(_, db)| db).filter(|db| !db.is_empty()),
                None,
            );
        }
        "View: Command Palette" => {
            crate::quick_open::open_quick_open(t);
        }
        "Help: Documentation" => {
            if let Err(e) = crate::url_opener::open_url(DOCS_URL) {
                t.toasts
                    .error(format!("Cannot open the documentation: {e}"));
            }
        }
        "Help: Check for Updates" => {
            if crate::self_update::SELF_UPDATE_SUPPORTED {
                t.check_for_updates(true);
            } else {
                t.toasts
                    .info("Updates for this version are delivered by the App Store.");
            }
        }
        "Help: About Tabular" => {
            t.show_about_dialog = true;
        }
        k if k.starts_with("Diagram: ") => return super::diagram_command_route::run(t, k),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::window_egui::split_view::tests::{Kind, add, fresh};

    #[test]
    fn split_commands_are_handled() {
        for key in [
            "View: Split Right",
            "View: Close Split",
            "View: Focus Other Pane",
            "View: Swap Panes",
        ] {
            assert!(run_extra_command(&mut Tabular::new(), key), "{key}");
            assert!(
                MENUS.iter().any(|(_, items)| items
                    .iter()
                    .any(|i| matches!(i, Item(_, k, _) if *k == key))),
                "{key} missing from the menu bar"
            );
        }
    }

    #[test]
    fn split_right_moves_capable_active_tab_right() {
        use crate::window_egui::split_view::tests::{Kind, add, fresh};
        let mut t = fresh();
        let sql = add(&mut t, Kind::Sql);
        let http = add(&mut t, Kind::Http);
        let (sql_id, http_id) = (t.query_tabs[sql].id, t.query_tabs[http].id);
        assert_eq!(t.active_tab_index, http);
        assert!(run_extra_command(&mut t, "View: Split Right"));
        assert_eq!(t.query_tabs[t.active_tab_index].id, sql_id);
        let split = t.split.clone().expect("split opened");
        assert_eq!(split.secondary_tab_id, http_id);
        assert_eq!(
            split.focus,
            crate::window_egui::split_view::SplitPane::Secondary
        );
    }

    #[test]
    fn send_request_targets_focused_http_tab() {
        use crate::window_egui::split_view::tests::{Kind, add, fresh};
        use crate::window_egui::split_view::{SplitPane, SplitView};
        let mut t = fresh();
        let left = add(&mut t, Kind::Http);
        let right = add(&mut t, Kind::Http);
        for i in [left, right] {
            if let Some(s) = t.query_tabs[i].http_client_state.as_mut() {
                s.url = "http://127.0.0.1:9/".into();
            }
        }
        crate::editor::switch_to_tab(&mut t, left);
        t.split = Some(SplitView {
            secondary_tab_id: t.query_tabs[right].id,
            focus: SplitPane::Secondary,
            ratio: 0.5,
        });
        assert!(run_extra_command(&mut t, "HTTP: Send Request"));
        let loading = |t: &Tabular, i: usize| {
            t.query_tabs[i]
                .http_client_state
                .as_ref()
                .is_some_and(|s| s.is_loading)
        };
        assert!(!loading(&t, left));
        assert!(loading(&t, right));
    }

    #[test]
    fn show_variables_command_needs_http_tab() {
        use crate::window_egui::split_view::tests::{Kind, add, fresh};
        let mut t = fresh();
        assert!(run_extra_command(&mut t, "HTTP: Show Variables"));
        assert!(
            t.toasts
                .messages()
                .contains(&"Open an HTTP request tab first"),
            "{:?}",
            t.toasts.messages()
        );
        let idx = add(&mut t, Kind::Http);
        crate::editor::switch_to_tab(&mut t, idx);
        assert!(run_extra_command(&mut t, "HTTP: Show Variables"));
        assert!(
            t.query_tabs[idx]
                .http_client_state
                .as_ref()
                .is_some_and(|s| s.open_vars_popover)
        );
    }

    #[test]
    fn get_token_command_requires_code_grant() {
        use crate::window_egui::split_view::tests::{Kind, add, fresh};
        let mut t = fresh();
        let idx = add(&mut t, Kind::Http);
        crate::editor::switch_to_tab(&mut t, idx);
        assert!(run_extra_command(&mut t, "HTTP: Get OAuth 2.0 Token"));
        assert!(
            t.toasts
                .messages()
                .contains(&"This request does not use OAuth 2.0 authorization code"),
        );
        let state = t.query_tabs[idx].http_client_state.as_mut().unwrap();
        assert!(state.oauth_action.is_none());
        state.auth_type = crate::models::structs::HttpAuthType::OAuth2;
        state.auth.oauth2_grant = crate::http_auth::OAuth2Grant::AuthorizationCode;
        assert!(run_extra_command(&mut t, "HTTP: Get OAuth 2.0 Token"));
        // Perintah hanya mengantre aksi; sign-in dimulai oleh tick tab.
        assert_eq!(
            t.query_tabs[idx]
                .http_client_state
                .as_ref()
                .unwrap()
                .oauth_action,
            Some(crate::http_client::AuthEditorAction::GetToken)
        );
    }

    #[test]
    fn new_stream_commands_open_tabs_with_kind() {
        use crate::models::structs::{HttpRequestTab, RequestKind};
        let mut t = fresh();
        assert!(run_extra_command(&mut t, "HTTP: New WebSocket Request"));
        let state = t.query_tabs[t.active_tab_index]
            .http_client_state
            .as_ref()
            .unwrap();
        assert_eq!(state.kind, RequestKind::WebSocket);
        assert_eq!(state.active_tab, HttpRequestTab::Message);
        assert!(run_extra_command(&mut t, "HTTP: New SSE Request"));
        let state = t.query_tabs[t.active_tab_index]
            .http_client_state
            .as_ref()
            .unwrap();
        assert_eq!(state.kind, RequestKind::Sse);
        assert!(run_extra_command(&mut t, "HTTP: Disconnect Stream"));
        assert!(
            t.toasts
                .messages()
                .contains(&"No open WebSocket or SSE connection in this tab")
        );
    }

    #[test]
    fn fetch_schema_command_requires_graphql_tab() {
        let mut t = fresh();
        let idx = add(&mut t, Kind::Http);
        crate::editor::switch_to_tab(&mut t, idx);
        assert!(run_extra_command(&mut t, "HTTP: Fetch GraphQL Schema"));
        assert!(
            t.toasts
                .messages()
                .contains(&"Open a GraphQL request first")
        );
        let state = t.query_tabs[idx].http_client_state.as_mut().unwrap();
        assert!(!state.graphql_ui.fetch_requested);
        state.body_type = crate::models::structs::HttpBodyType::GraphQL;
        assert!(run_extra_command(&mut t, "HTTP: Fetch GraphQL Schema"));
        // Perintah hanya mengantre; pengambilan dimulai oleh tick tab.
        let state = t.query_tabs[idx].http_client_state.as_ref().unwrap();
        assert!(state.graphql_ui.fetch_requested);
        assert!(state.graphql_ui.fetching.is_none());
    }

    #[test]
    fn compare_last_two_needs_two_responses() {
        use crate::window_egui::split_view::tests::{Kind, add, fresh};
        let mut t = fresh();
        let idx = add(&mut t, Kind::Http);
        crate::editor::switch_to_tab(&mut t, idx);
        assert!(run_extra_command(
            &mut t,
            "HTTP: Compare Last Two Responses"
        ));
        assert!(
            t.toasts
                .messages()
                .contains(&"Send this request twice to compare responses"),
            "{:?}",
            t.toasts.messages()
        );
        assert!(t.http_diff.is_none());
    }

    #[test]
    fn clear_session_variables_command_clears_scope() {
        use crate::http_script::scope_key;
        use crate::window_egui::split_view::tests::{Kind, add, fresh};
        let mut t = fresh();
        let idx = add(&mut t, Kind::Http);
        crate::editor::switch_to_tab(&mut t, idx);
        let dev = scope_key(Some("ws1"), None, "Development");
        let prod = scope_key(Some("ws1"), None, "Production");
        if let Some(s) = t.query_tabs[idx].http_client_state.as_mut() {
            s.saved_workspace_id = Some("ws1".into());
            s.vars_scope = dev.clone();
        }
        let kv = [("tok".to_string(), "x".to_string())];
        t.http_runtime_vars.apply(&dev, &kv);
        t.http_runtime_vars.apply(&prod, &kv);
        assert!(run_extra_command(&mut t, "HTTP: Clear Session Variables"));
        assert!(t.http_runtime_vars.vars(&dev).is_empty());
        assert_eq!(t.http_runtime_vars.vars(&prod).len(), 1);
    }

    const NEW_COMMANDS: &[&str] = &[
        "Git: Create Pull Request…",
        "Project: Security Audit Schedule",
        "HTTP: Compare Last Two Responses",
        "HTTP: Get OAuth 2.0 Token",
        "HTTP: Fetch GraphQL Schema",
        "HTTP: Import Collection",
        "HTTP: Show Variables",
        "HTTP: Clear Session Variables",
        "HTTP: Client Settings",
        "HTTP: Manage Cookies",
        "Git: Fetch",
        "Git: Pull",
        "Git: Push",
        "Git: Commit",
        "Git: Open Graph",
        "Git: Stage Selected Lines",
        "Git: Unstage Selected Lines",
        "Git: Discard Selected Lines",
        "Git: Open Next Conflict",
        "Git: Stash Changes…",
        "Git: Stash Staged Changes…",
        "Git: Show Reflog",
        "Git: Add Worktree…",
        "Git: Update Submodules",
        "HTTP: New Request",
        "HTTP: Send Request",
        "Tests: Run Suite",
        "Database: Schema Compare",
        "Redis: Pub/Sub Monitor",
        "Diagram: Undo",
        "Diagram: Redo",
        "Project: Migrations",
        "Tests: Data Set",
        "Tests: Set OpenAPI Contract",
        "Tests: Run Load Test",
        "Diagram: Select All Tables",
        "Diagram: Align Left",
        "Diagram: Align Center",
        "Diagram: Align Right",
        "Diagram: Align Top",
        "Diagram: Align Middle",
        "Diagram: Align Bottom",
        "Diagram: Distribute Horizontally",
        "Diagram: Distribute Vertically",
        "Diagram: Arrange by Relations (Top to Bottom)",
        "Diagram: Arrange by Relations (Left to Right)",
        "Diagram: Auto Arrange",
        "Database: New MongoDB Query",
        "Diagram: Crow's Foot Notation",
        "Diagram: Show Keys Only",
        "Diagram: Show All Columns",
        "Diagram: Minimap",
        "Query: Stop Fetching",
        "Query: Run Statement at Cursor",
        "Query: Run All",
        "Query: Run Without Row Limit",
        "View: Toggle Pin Result",
        "View: Open Themes Folder",
        "View: Reload Custom Theme",
        "View: Show All Activity Bar Items",
        "View: Toggle Performance Overlay",
        "View: Open Result in New Window",
        "View: Move Tab to New Window",
        "Git: Cancel Network Operation",
        "Diagram: Export as PNG…",
        "Diagram: Export as PDF…",
        "Diagram: Export as DBML…",
        "Diagram: Import DBML…",
        "Diagram: Import SQL DDL…",
        "Logs: Open Log File...",
        "Logs: Open as Log",
        "Diagram: Data Dictionary…",
        "Tools: Browse Files over SSH",
        "Diagram: New Table…",
        "Diagram: Generate DDL from Design…",
        "Diagram: Discard All Designs",
        "Git: Toggle Syntax Highlighting in Diffs",
        "Git: Toggle Changed-Word Highlighting",
        "Git: Toggle Blame",
        "Git: File History of Current File",
        "Git: Interactive Rebase…",
        "Project: Environments Matrix",
        "Database: Generate Test Data",
        "Database: Import from DataGrip",
        "Database: Import from TablePlus",
        "Database: Manage Profiles",
    ];

    #[test]
    fn new_mongo_query_opens_template_tab() {
        let mut t = Tabular::new();
        let tabs = t.query_tabs.len();
        assert!(run_extra_command(&mut t, "Database: New MongoDB Query"));
        assert_eq!(t.query_tabs.len(), tabs, "no Mongo target: no tab");

        t.connections
            .push(crate::models::structs::ConnectionConfig {
                id: Some(77),
                name: "mongo".into(),
                connection_type: crate::models::enums::DatabaseType::MongoDB,
                database: "shop".into(),
                ..Default::default()
            });
        t.current_connection_id = Some(77);
        crate::editor::create_new_tab_with_connection_and_database(
            &mut t,
            "Collection: shop.orders".into(),
            String::new(),
            Some(77),
            Some("shop".into()),
        );
        assert!(run_extra_command(&mut t, "Database: New MongoDB Query"));
        let tab = &t.query_tabs[t.active_tab_index];
        assert_eq!(tab.connection_id, Some(77));
        assert_eq!(tab.database_name.as_deref(), Some("shop"));
        let cmd = crate::data_transfer::mongo_source::parse_mongo_command(&tab.content)
            .expect("template");
        assert_eq!(cmd.collection(), "orders");
    }

    #[test]
    fn schema_diff_alias_opens_schema_compare() {
        let mut t = Tabular::new();
        assert!(run_extra_command(&mut t, "Database: Schema Diff"));
        let tab = &t.query_tabs[t.active_tab_index];
        assert!(tab.schema_compare_state.is_some());
        // Alias lama tidak tampil di menu/palette, hanya ditangani.
        assert!(!command_keys().any(|k| k == "Database: Schema Diff"));
    }

    #[test]
    fn project_home_command_is_handled() {
        let mut t = Tabular::new();
        t.projects.loaded = true;
        t.projects.list.clear();
        t.projects.ui.active_id = None;
        assert!(run_extra_command(&mut t, "Project: Home"));
        assert!(command_keys().any(|k| k == "Project: Home"));
    }

    #[cfg(unix)]
    #[test]
    fn terminal_commands_are_handled() {
        let _g = crate::terminal::test_lock();
        let mut t = Tabular::new();
        t.projects.loaded = true;
        t.projects.list.clear();
        t.projects.ui.active_id = None;
        t.git.repos_loaded = true;
        t.terminal.shell_override = Some(("/bin/sh".into(), Vec::new()));
        for key in ["View: Toggle Terminal", "Tools: New Terminal"] {
            assert!(command_keys().any(|k| k == key), "{key} not listed");
        }
        assert!(run_extra_command(&mut t, "View: Toggle Terminal"));
        assert!(t.terminal.visible);
        assert_eq!(t.terminal.tabs.len(), 1);
        assert!(run_extra_command(&mut t, "Tools: New Terminal"));
        assert_eq!(t.terminal.tabs.len(), 2);
        assert!(run_extra_command(&mut t, "View: Toggle Terminal"));
        assert!(!t.terminal.visible);
    }

    #[test]
    fn dev_toolbox_command_is_handled() {
        let mut t = Tabular::new();
        assert!(run_extra_command(&mut t, "Tools: Dev Toolbox"));
        assert!(command_keys().any(|k| k == "Tools: Dev Toolbox"));
        assert_eq!(
            t.query_tabs
                .iter()
                .filter(|q| q.dev_toolbox_state.is_some())
                .count(),
            1
        );
        assert!(run_extra_command(&mut t, "Tools: Explain Cron Expression"));
        let tool = t
            .query_tabs
            .iter()
            .find_map(|q| q.dev_toolbox_state.as_ref())
            .map(|s| s.tool);
        assert_eq!(tool, Some(crate::window_egui::dev_toolbox_ui::Tool::Cron));
        assert!(run_extra_command(&mut t, "Tools: Decode JWT"));
    }

    #[test]
    fn api_docs_command_is_handled() {
        let mut t = Tabular::new();
        t.projects.loaded = true;
        t.projects.list.clear();
        t.projects.ui.active_id = None;
        t.yaak_workspaces = vec![crate::http_collection::HttpWorkspace {
            id: "only".into(),
            name: "Only".into(),
            ..Default::default()
        }];
        assert!(command_keys().any(|k| k == "Project: API Documentation"));
        assert!(run_extra_command(&mut t, "Project: API Documentation"));
        assert!(t.api_docs.open);
        assert_eq!(t.api_docs.workspace_id.as_deref(), Some("only"));
    }

    #[test]
    fn mock_command_is_handled() {
        let mut t = Tabular::new();
        t.mock_servers.clear();
        t.projects.loaded = true;
        t.projects.list.clear();
        t.projects.ui.active_id = None;
        assert!(command_keys().any(|k| k == "HTTP: Mock Server"));
        // Lebih dari satu collection tanpa project aktif: tidak ada tab, hanya toast.
        t.yaak_workspaces = vec![
            crate::http_collection::HttpWorkspace {
                id: "a".into(),
                name: "A".into(),
                ..Default::default()
            },
            crate::http_collection::HttpWorkspace {
                id: "b".into(),
                name: "B".into(),
                ..Default::default()
            },
        ];
        let mock_tabs = |t: &Tabular| {
            t.query_tabs
                .iter()
                .filter(|q| q.mock_server_state.is_some())
                .count()
        };
        assert!(run_extra_command(&mut t, "HTTP: Mock Server"));
        assert_eq!(mock_tabs(&t), 0);
        t.yaak_workspaces.truncate(1);
        assert!(run_extra_command(&mut t, "HTTP: Mock Server"));
        assert_eq!(mock_tabs(&t), 1);
        assert!(t.mock_servers.is_empty(), "never started automatically");
    }

    #[test]
    fn table_trail_command_is_handled() {
        let mut t = Tabular::new();
        assert!(run_extra_command(&mut t, "Project: Table Trail"));
        assert!(command_keys().any(|k| k == "Project: Table Trail"));
        assert!(!t.trail.open);
    }

    #[test]
    fn import_collection_command_is_registered() {
        let mut t = Tabular::new();
        assert!(run_extra_command(&mut t, "HTTP: Import Collection"));
        // Picker dibuka pada frame berikutnya, bukan di dalam handler.
        assert_eq!(
            t.http_import.pick,
            Some(super::super::http_import_ui::PickKind::Any)
        );
        assert!(command_keys().any(|k| k == "HTTP: Import Collection"));
    }

    #[test]
    fn new_palette_commands_are_handled() {
        for key in NEW_COMMANDS {
            let mut t = Tabular::new();
            t.git.repos.clear();
            assert!(run_extra_command(&mut t, key), "{key} has no handler");
            assert!(
                command_keys().any(|k| k == *key),
                "{key} is not in a menu or the palette"
            );
        }
    }

    #[test]
    fn header_shows_menus_cases() {
        assert!(header_shows_menus(false, false));
        assert!(header_shows_menus(true, true));
        assert!(!header_shows_menus(true, false));
    }

    fn reveal(f10: bool, escape: bool, in_header: bool, popup: bool) -> RevealInput {
        RevealInput {
            f10_pressed: f10,
            escape_pressed: escape,
            pointer_in_header: in_header,
            popup_open: popup,
        }
    }

    #[test]
    fn f10_reveals_and_stays_while_pointer_is_elsewhere() {
        let mut state = HeaderReveal::default();
        state = state.next(reveal(true, false, false, false));
        assert!(state.revealed);
        // Pointer di bawah header: menu tetap tampil karena dibuka keyboard.
        state = state.next(reveal(false, false, false, false));
        assert!(state.revealed);
        // F10 lagi menutup.
        state = state.next(reveal(true, false, false, false));
        assert!(!state.revealed);
    }

    #[test]
    fn escape_closes_a_keyboard_reveal() {
        let state = HeaderReveal::default().next(reveal(true, false, false, false));
        assert!(!state.next(reveal(false, true, false, false)).revealed);
        // Esc milik popup yang terbuka tidak menutup header.
        assert!(state.next(reveal(false, true, false, true)).revealed);
    }

    #[test]
    fn hover_reveals_and_leaving_hides() {
        let state = HeaderReveal::default().next(reveal(false, false, true, false));
        assert!(state.revealed);
        assert!(!state.next(reveal(false, false, false, false)).revealed);
        // Menu popup yang terbuka menahan header saat pointer turun ke popup.
        assert!(state.next(reveal(false, false, false, true)).revealed);
    }

    #[test]
    fn mobile_menus_hide_only_what_needs_a_computer() {
        let shown = |mobile| -> Vec<&str> {
            MENUS
                .iter()
                .flat_map(|(_, entries)| visible_entries(entries, mobile))
                .filter_map(|e| match e {
                    Item(_, key, _) => Some(*key),
                    Separator => None,
                })
                .collect()
        };
        let desktop = shown(false);
        let mobile = shown(true);
        for key in ["Tools: New Terminal", "Git: Push", "Tools: Agent Access"] {
            assert!(desktop.contains(&key), "{key}");
            assert!(!mobile.contains(&key), "{key}");
        }
        for key in [
            "Git: Merge Requests Assigned to Me",
            "Git: Repair Host",
            "Git: Merge and Repair Merge Request",
            "View: Toggle Terminal",
            "Tools: New SSH Session",
            "Query: New Tab",
            "Preferences: Settings",
        ] {
            assert!(mobile.contains(&key), "{key}");
        }
        for (title, entries) in MENUS {
            let list = visible_entries(entries, true);
            assert!(!list.is_empty(), "{title} is empty on iPad");
            assert!(matches!(list.first(), Some(Item(..))), "{title}");
            assert!(matches!(list.last(), Some(Item(..))), "{title}");
            assert!(
                !list.windows(2).any(|w| matches!(w, [Separator, Separator])),
                "{title} has a double separator"
            );
        }
    }

    #[test]
    fn every_menu_label_is_unique_within_its_menu_and_dialogs_use_ellipsis() {
        for (title, entries) in MENUS {
            let mut seen = std::collections::HashSet::new();
            for entry in entries.iter() {
                if let Item(label, _, _) = entry {
                    assert!(seen.insert(*label), "duplicate \"{label}\" in {title}");
                    // Satu bentuk elipsis di menu.
                    assert!(!label.contains("..."), "use … in \"{label}\"");
                }
            }
        }
    }

    #[test]
    fn new_palette_commands_are_handled_by_the_extra_executor() {
        // Kunci yang hanya ada di menu/palette baru harus dikenali; perintah
        // lama ditangani `editor::execute_command`.
        let known_old = [
            "Query: ",
            "File: ",
            "Data: ",
            "Editor: ",
            "Transaction: ",
            "DBA: ",
            "Plugins: ",
            "Preferences: ",
            "Help: Keyboard Shortcuts",
            "View: Refresh",
        ];
        for (title, _) in PALETTE_COMMANDS {
            assert!(
                !known_old.iter().any(|p| title.starts_with(p)),
                "{title} collides with an existing palette command"
            );
        }
        for (_, entries) in MENUS {
            for entry in entries.iter() {
                if let Item(_, command, _) = entry
                    && !known_old.iter().any(|p| command.starts_with(p))
                {
                    assert!(
                        PALETTE_COMMANDS.iter().any(|(t, _)| t == command)
                            || *command == "View: Command Palette",
                        "menu command {command} is not listed for the palette"
                    );
                }
            }
        }
    }

    #[test]
    fn stop_command_is_registered() {
        assert!(command_keys().any(|k| k == "Query: Stop Fetching"));
        let spec = crate::keymap::ACTIONS
            .iter()
            .find(|a| a.action == Action::StopQuery)
            .expect("keymap action");
        assert_eq!(spec.id, "stop_query");
        let mut t = Tabular::new();
        assert!(run_extra_command(&mut t, "Query: Stop Fetching"));
    }
}
