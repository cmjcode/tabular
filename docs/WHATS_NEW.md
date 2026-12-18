# What's New in Tabular

## 1.18.0

### Undo and redo in diagrams

- Changes to a database diagram (moving tables, groups, relations, notes,
  layouts) can be undone with Cmd Z and redone with Cmd Shift Z, from the
  toolbar or from the new **Diagram** menu. A schema reload, a JSON import,
  linking or unlinking a database, and a merge from the database start a new
  history.
- Moving a table or group is now always saved, also when "Prevent table & group
  overlap" is off.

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
