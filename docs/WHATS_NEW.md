<!--
Release checklist: add a "## <version>" section at the top for every release,
newest first. A test checks that the top heading is a valid version that is not
newer than the app (Cargo.toml), so bump the app version together with it.
Tabular shows this page once after an upgrade (Help > What's New any time).
-->

# What's New in Tabular

## 1.18.0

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
