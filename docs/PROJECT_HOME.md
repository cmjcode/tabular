# Project Home and the trail

Project Home is one page per project that shows where the project stands across
Tabular's tools. The trail answers "what uses this table?" and "what does this
endpoint touch?" without leaving the tool you are in.

## Open Project Home

Choosing a project in the project switcher opens its Project Home straight away. To
come back to it later, use any of these:

- **Project > Project Home** in the menu bar, or **Project: Home** in the command palette.
- The house icon at the top of the activity bar on the left.
- The project name in the status bar.

Without an active project, Tabular shows an error and opens nothing. Project Home never
shows a summary of "All projects". Each project gets one tab; opening it again switches to
that tab. The tab comes back after a restart, unless the project was deleted.

## Layout

The header shows the project name and its active environment. Below it, a row of
summary tiles gives the state at a glance: connections, cloned repositories, test
suites, the security audit verdict, data health and API test coverage. A tile with a
tool behind it opens that tool when clicked.

The cards follow in two columns (one in a narrow window): the long lists, Connections
and Endpoints without tests, on the left and the status cards on the right. A row that
opens something highlights under the pointer and can be clicked anywhere along its
width. Verdicts are colour-coded: green for good, amber for attention, red for failing.

## What each card shows

| Card | Shows | Comes from | Click opens |
|---|---|---|---|
| Connections | Name, engine and environment of each project connection | The project's connection folder and linked connections | A query tab on that connection; **Open diagram** in the card header opens the default diagram |
| Repositories | Each repository linked to the project, its branch and how far it is ahead or behind | The Git sidebar's repository list (diagram groups, API folders, repo setups) | The Git graph. A repository with no local folder shows "Not cloned" |
| Test suites | Step count and the verdict and pass rate of the last run | `http_tests/` suites and runs of the project | The suite |
| Security audit | Verdict, open findings and worst severity of the last audit, or "Never run" | The last saved audit run and the accepted findings | Project > Security Audit |
| Data health | Verdict of the last data check run and the names of failing checks | `data_checks/<project id>.json` and its runs | Project > Data Health |
| Endpoints without tests | How many endpoints of the project's HTTP collection no enabled step of any suite calls, a coverage bar, and the first 8 | The project's HTTP collection and all its suites, matched the same way as the coverage in a suite report | **Generate tests…** in the card header opens Integration Tests |
| Recent activity | The last test runs, audit and data check run, newest first (up to 10) | The same runs as above | The tool the run came from |

The summary loads in the background, so the cards show a spinner first. **Refresh** loads it
again. A load that fails shows the message and **Retry**. A card with nothing to show yet
(no audit, no data checks, no migrations) has a button that opens its tool.

## The trail from a table

Right-click a table in the database sidebar:

- **Show Endpoints Using This Table**
- **Show Code**
- **Show Tests**

All three open the same trail window and scroll to their section. **Project > Table Trail…**
does the same for the table browsed in the active tab.

- **Endpoints**: the endpoints a diagram links to the table, plus the saved HTTP requests that
  list the table. Each shows how many test steps call it, or "no test". Click to open the
  request.
- **Tests**: suites whose HTTP steps call those endpoints, and suites whose database steps read
  the table.
- **Code**: lines in the linked repositories that mention the table, strongest matches (SQL or
  ORM context) first, up to 40. Click to open the file in the File Viewer.

## The trail from an endpoint

Right-click a request in the APIs sidebar and choose **Show Tables and Tests**. The window
lists the tables a diagram links to the endpoint (click to open the diagram focused on the
table), the suites that call it, and where the route is defined. When the request's API folder
has a local repository, the source opens in the File Viewer.

A diagram link is matched by the request id first, so a renamed request keeps its links. Without
an id match, the link is matched by method and path.

## What the trail reads

- Only what is already linked: diagrams on this computer and shared diagrams, the HTTP
  collection, the project's suites, and the repositories linked to diagram groups, API folders
  or repo setups. It never runs git and never reads any other folder.
- Code snippets pass through the same secret redaction as the AI chat context.
- Nothing in Project Home or the trail holds a password, token, row value or response body.

## Limits

- The File Viewer opens a code file at the top; it does not jump to the line yet.
- The code search needs a linked repository. Without one, the trail says so.
- Without a diagram for the database, the trail shows only endpoints from saved requests that
  list the table.
