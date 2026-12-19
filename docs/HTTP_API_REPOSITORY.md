# HTTP API folders linked to a code repository

A folder in the **APIs** sidebar can point at the code of the API it holds.
Tabular then reads that code to create every endpoint as a saved request,
links each endpoint to the database tables it uses in the diagram, and designs
integration tests that can span several APIs.

To create the folders, their repository links and endpoints for a whole repository
(one folder per microservice) in one step, see [REPO_SETUP.md](REPO_SETUP.md).

## Linking a repository

Right-click a folder and choose **Set Repository…** (or **Edit Repository…**).
The dialog is the same as the one for diagram groups
([DIAGRAM_GROUP_REPOSITORY.md](DIAGRAM_GROUP_REPOSITORY.md)):

| Field | Where it is stored | Notes |
|---|---|---|
| Git URL | In the HTTP collection (`http_collections/<workspace>.json`), exported with **Export All Data** | URLs with a password or token cannot be saved |
| Project folder | Only on this computer, in `{data dir}/diagram_repo_paths.json` | Used first when it exists; otherwise a private clone of the URL is used |

Folders with a repository show a git icon in the sidebar. **Open Folder
Location** opens the local project folder.

Server sync of HTTP collections sends requests and folder names only, so the
git URL of a folder stays on the devices where it was set or imported.

## The link to diagram groups

An HTTP API folder and a diagram group are linked when they point at the same
repository. Tabular compares the git URLs after normalising them, so
`https://github.com/Org/App.git`, `git@github.com:org/app` and
`ssh://git@github.com/org/app` are the same repository. When only a project
folder is set, its `origin` remote is used.

- In the APIs sidebar, **Linked Diagram Groups…** opens the diagram and focuses
  the linked group. With several groups, a list lets you pick one.
- In the diagram, right-click a group title and choose **HTTP API Folders…** to
  show the linked folder in the sidebar.

## Generate Endpoints from Repo (AI)

Right-click the folder and choose **Generate Endpoints from Repo (AI)**, or
press **Save & Generate Endpoints** in the repository dialog.

1. **Prepare the code.** Same as the diagram group scan: a local folder is read
   in place, a URL is cloned with depth 1 into `{data dir}/agent-workspace/repos/`.
2. **Find routes.** Every source file git knows about is searched for route
   definitions. Test files, `node_modules`, `vendor`, build output and files over
   1 MB are skipped. Supported without AI:

   | Language | Frameworks |
   |---|---|
   | JavaScript / TypeScript | Express, Koa, Fastify, Hono, NestJS, Next.js (`app/**/route.ts`, `pages/api`), SvelteKit (`+server.ts`) |
   | Python | FastAPI, Flask (including blueprints), Django `urls.py`, Django REST Framework routers |
   | PHP | Laravel (`routes/api.php` adds `/api`, `Route::prefix()->group`, `resource`, `apiResource`), Symfony attributes |
   | Ruby | Rails `config/routes.rb` (`namespace`, `scope`, `resources … only:`) |
   | Go | Gin, Echo, Fiber, chi, gorilla/mux, `net/http` (Go 1.22 `"GET /path"`) |
   | Rust | Axum, Actix Web, Rocket |
   | Java / Kotlin | Spring (`@RequestMapping` on the class plus `@GetMapping` …), JAX-RS |
   | C# | ASP.NET controllers (`[Route("api/[controller]")]`, `[HttpGet]`), minimal APIs with `MapGroup` |

3. **Find missed endpoints (AI).** When the AI backend can read the repository
   (Claude Code, Gemini CLI, or agy/Custom CLI in a private copy), it lists the
   endpoints the route search missed, such as routers mounted in another file.
4. **Document every endpoint (AI).** Endpoints are sent in batches of 20,
   grouped by file, so large APIs are documented completely. Three batches run
   at the same time by default; change **Parallel AI batches** (1 to 6) next to
   **Rescan** for the next run. Higher values are faster but use more of your AI
   quota. For each endpoint
   the AI fills in a name, description, path and query parameters, headers,
   auth (bearer, basic or API key), body type and example, a response example,
   status codes, the source line and the database tables it reads or writes.
   Table names are matched to the tables of the linked diagrams.

API providers (not CLI agents) cannot open files. They receive the source of
the route files, up to 60 KB per batch, with string literals that look like
passwords, tokens or keys replaced by `«redacted»`.

If no AI backend is ready or a batch fails, the endpoints from the route search
are still listed with their method and path; the window says so.

### Several folders at once

Each folder has its own generation job and window, so you can generate
endpoints for several folders or repositories at the same time. Starting a
folder again while its job is running only brings its window back. Close a
window to keep its job running in the background: a notification appears and
the window opens again when the endpoints are ready. **Cancel** stops the job.
All jobs together run at most 6 AI turns at once; extra batches wait for a
free turn.

### Reviewing and adding

Each row shows the method, path, name, the tables it uses, **AI** or **TEXT**
(route search only) and **exists** when the folder already has a request for the
same method and path. Click a row to see its parameters, body and response
examples. New endpoints start selected; existing ones do not.

- **Base URL** is detected from the code when possible (for example the port the
  server listens on), otherwise it follows the framework default.
- **Group into sub-folders by resource** creates one sub-folder per resource,
  such as `users` for `/api/v1/users/{id}`.
- **Link endpoints to diagram tables** is on when a linked diagram group exists.
- **Also generate business process** starts [business process
  generation](#business-processes-ai) for the linked diagrams that are open,
  right after the links are added. Diagrams that are not open get the links
  only; generate their processes from the diagram later.

**Add N endpoint(s)** creates the requests. Selected rows that already exist are
updated in place; tokens, passwords and API key values you already entered are
kept. Path parameters in the URL get their example value, and the route template
is kept with the request so later links still use `/users/{id}`.

**Link Endpoints to Diagram Tables** in the folder menu repeats the linking for
requests that already have tables, for example after you link a new diagram group.

## Endpoints in the database diagram

Linked endpoints are stored in the diagram, so they are saved to the diagram
file and the `diagram_by_tabular` table together with
groups and notes. A diagram that is not open is updated in its local file; open
it and save it to share the links.

By default endpoints are listed in the **API panel** on the left of the diagram
(the *Rail* mode), and the canvas stays a plain ERD:

- The panel groups endpoints by their main table (the table named in the path,
  otherwise the first table the endpoint writes), so `/panens`, `/panens/{id}`
  and `/panens_filter_date` all sit under `panens`. Each row shows the method,
  the full path and the operations the endpoint performs (**C**reate, **R**ead,
  **U**pdate, **D**elete).
- Click an endpoint to show its process card next to the tables it uses. The
  other tables are dimmed, the lines carry the operation and step numbers, and
  the process plays. Click the row again, or press Esc, to clear it.
- Hover a step to outline its table; hover a table to highlight the steps that
  use it.
- Each table header shows a badge such as **API 6 · CRUD**: six endpoints use
  the table, and together they create, read, update and delete it.
- The **CRUD matrix** tab counts endpoints per table and operation. Click a
  number to list those endpoints; click a table name to jump to it.
- Double-click a table name in the list to jump to that table. The filter box
  matches method, path, summary and table names. The chevron hides the panel.

The diagram menu controls how endpoints are shown:

| Setting | Options |
|---|---|
| **Show API endpoints** | Hides or shows cards and badges |
| **API endpoints as** | **Rail**: the API panel beside the diagram; the selected endpoint shows its process card next to its tables. **Badges**: only the blue **API n** badge on each table header. **Both** (default): the API panel and the badges |

Working with cards (only the endpoint selected in the API panel has a card; it
is placed next to its tables and always shows all its steps, at any zoom):

- Select an endpoint in the API panel to show its card and its lines to the
  tables. The view centres on the card at 50% zoom. Clicking the card plays its
  process and never hides it.
- Drag a card to move it. It keeps that place until the diagram tab is closed.
- Line colour follows the operation: blue for reads (arrow from the table),
  green for insert, update and upsert, red for delete (arrow to the table), grey
  when the operation is unknown. A table that is both read and written gets the
  write colour and a two-way arrow.
- Right-click a card for **Open Request**, **Copy as Mermaid**, **Generate
  Business Process (AI)** / **Regenerate** and **Remove Card**. Removing a card also unlinks its endpoint
  from the tables.
- With badges on, click a badge for the endpoint panel: filter, open an
  endpoint's request in the HTTP client, show its card, or unlink it from the
  table. Unlinking the last table of a card that has no steps removes the card.
- Diagram search (Cmd+F) finds endpoints by method or path. With the API panel
  on, the result opens the endpoint's card; with badges only, it jumps to the
  table.
- **Esc** or a click on empty canvas clears the selection.
- Links to tables that disappear from the schema are removed on the next schema
  sync. Steps that pointed at such a table keep their text. Focus and group tabs
  show the cards that touch their tables, read-only.

## Business processes (AI)

A card can show the business process behind its endpoint: the steps the code
runs in order, such as auth, validation, database reads and writes, calls to
other services, queue messages and the response, with the table, columns and
`path/file:line` of each step.

Start it from the diagram:

- right-click a group title and choose **Generate Business Process (AI)** for
  every card of that group's repository;
- right-click a card and choose **Generate Business Process (AI)**, or
  **Regenerate** when it already has steps;
- press **Regenerate** in the card's Process panel.

The same code preparation and AI backend as endpoint generation are used.
Cards are sent in batches of 6, grouped by source file, and share the limit of
6 AI turns at once with the other jobs. A progress window shows each step; it
has **Cancel**, and **Run in Background** hides it until a notification says the
job is done. When the job ends, the window lists how many cards were generated,
how many were unchanged and which failed.

- Table names in the steps are matched to the diagram. A step whose table is
  not in the diagram keeps its text without a line. New tables found in the
  steps are linked to the endpoint.
- Tabular records the files the AI read and a hash of their content. The next
  run skips cards whose files have not changed; **Regenerate** on a card always
  runs it again.
- API providers see route snippets only, not the whole repository. Their cards
  are labelled **partial**; a CLI agent (Claude Code, Gemini CLI) gives more
  complete processes.
- Without an AI backend, cards still show their tables from the links and say
  **No business process yet**.
- The Mac App Store build cannot start external processes, so generation is not
  available there.

### Playing a process

Double-click a card to focus it: the other cards and unrelated tables fade, the
view zooms to the card and its tables, and the process plays. The request
enters the card, each step lights up in turn, a particle runs along the line
to its table in the direction of the data, and the table's header and columns
pulse. The response leaves the card at the end. Playback stops by itself.

The bar under the card has Play / Pause (**Space**), Previous step, Next step,
speed (0.5×, 1×, 2×), Replay and Close. A card without steps plays one step per
linked table.

The **Process** panel opens for the selected card. It shows the summary, the
commit and time the process was generated from, **Tables involved** with
C / R / U / D badges and step numbers (click to jump to the table), and every
step with its detail, condition and source (click to play from that step).

### Export

- **Copy as Mermaid** on a card copies its process as a Mermaid `flowchart`:
  steps in order, tables as cylinders, arrows in the direction of the data,
  and conditional steps as dotted arrows labelled with the condition.
- **Export → Business processes (Mermaid .md)…** in the diagram toolbar writes
  one Markdown file with a flowchart per card, ordered by path.
- AI agents read the same processes through the MCP tool `describe_diagram`
  ([MCP.md](MCP.md)).

### Compatibility

Cards and steps are saved in the diagram (`flow_cards`). Older Tabular versions
open these diagrams but drop the cards when they save them. The cards come back
from the endpoint links the next time a current version opens the diagram; the
steps need to be generated again.

## Integration tests

Integration tests live in a tab per project. Click the **Integration Testing**
button in the top bar, next to the project name. The tab opens the project's
most recent suite, or a new empty suite when the project has none yet. A suite
is an ordered list of HTTP steps that pass data to each other.

The tab has four views at the top right: **Quick test**, **Results**, **Steps**
and **History**. An empty suite opens on **Quick test**; a suite that has run
before opens on **Results**.

### Quick test

**Quick test** is a short form for testing an API without building steps by
hand:

1. **Server**: the project, its active environment and the base URL of each API
   folder. Production is refused; switch the project to Development or Staging.
2. **Sign in**: pick the sign-in request (Tabular suggests requests that look
   like a login: a POST to a path such as `/login`, `/auth` or `/token` with a
   password field), choose **No sign-in**, or **Let AI find it**. Enter the
   user name and password. **Check sign-in** sends only that request and shows
   whether it worked and where the token is (a JSON field, a header or a
   cookie).
3. **What to test**: tick the API folders and, inside each folder, the areas
   (the first path segment, e.g. `orders`). Choose the depth:
   - **Quick check**: one step per GET endpoint without path parameters, which
     must answer below 400. No AI, no data is created, runs right away.
   - **Full flows**: the AI designs create, read, update and delete flows with
     cleanup, then the steps are validated against the server and fixed (see
     below). An optional focus text steers the AI.

**Start** saves the choices in the suite, signs in, creates the steps and runs
them; the form shows the progress and **Cancel** stops it. When it finishes,
the tab switches to **Results**.

The account is stored as `{{login_user}}` and `{{login_password}}`. In a
project with an environment, the user name goes to the environment and the
password to the OS keychain; otherwise both are suite variables. The password
is never sent to the AI: prompts only name the `{{login_password}}` variable.
The sign-in step is a Setup step with id `s_login` that keeps the token in
`{{token}}`; other steps send it as `Bearer {{token}}`.

Right-click an API folder and choose **Generate Integration Tests (AI)…** to
open the same form with that folder ticked.

### Let AI fill the quick test from the repository

On an empty Quick test form, **Read the repository** (also under
**Project > Quick Test from Repository (AI)**) lets the AI read the project's code
repository and fill the form for you.

- **Which repository**: the one linked to an API folder of the project, or the
  project's repository URL. The suite must belong to a project. If the project has
  no endpoints yet, Tabular first finds them in the repository, then continues.
- **What is read**: the AI finds the app's business flows (for example "create
  vendor, create purchase order, submit, approve"), the server address, and how to
  sign in. With Claude Code or Gemini it reads the repository itself. In API-key AI
  mode it only sees excerpts (README, `.env.example`, compose files, seeders and
  the route list), and secrets are redacted before sending. It can only point to
  requests that exist in your API folders.
- **What Tabular checks**: before you confirm, Tabular sends a GET to the proposed
  server and, when the password is already saved, tries the sign-in. The card shows
  the result of each check and where each value came from. The address and
  account checked are the ones the run will use (a non-empty suite value wins over
  the environment, as in a normal run). On Production the server and sign-in
  checks are skipped and running is refused.
- **Passwords**: with Claude Code or Gemini CLI the agent reads the repository
  itself (read-only) and could open local files such as `.env`. Tabular never
  sends the password you typed to the AI, and it redacts secrets from the AI's
  reply before storing or sharing the flows. Variables that already have a value
  in the environment or the suite are not overwritten.
- **Three buttons**: **Use this and run** fills the form and starts the test,
  **Use without running** only fills the form and saves the flows, **Discard**
  drops the proposal.
- **Results per flow**: after a run, Results shows a "Flows" card with each flow as
  passed, failed at a step, or not run, above "What to fix". Full flows creates one
  group per flow named after it. With chosen flows, once the new steps are
  generated they replace the existing steps in the groups named after those flows
  (a failed or cancelled generation leaves them as they were).
- **Shared with the team**: the flows are saved with the project and travel with a
  shared project (see [Projects](PROJECTS.md#business-flows)). Teammates see the
  same flows in their Quick test; steps whose request is missing on their computer
  show "Not in your API requests yet".

Limitations: flows sync with the shared project and the newest whole set wins (no
per-flow merge); removing all flows does not propagate to teammates; the quality of
the proposal depends on the AI backend.

### Steps, phases and groups

Each step has a **phase**, and the list always shows the execution order:

1. **Setup** steps run first, for example login or master data the tests need.
2. **Test** steps run next, group by group.
3. **Cleanup** steps run last and remove the test data.

**Groups** split a suite into business areas, for example *Purchasing*,
*Plant* and *Sales* in an ERP. Add groups in the left column, rename or reorder
them from their context menu, and assign a step to a group in its details.
Select a group and click **Run Purchasing** to test only that group. Steps the
group depends on run too, even when they belong to another group. For example,
*Plant* needs the purchase order that *Purchasing* creates, so that step runs
as well. These steps are shown in italics under their own heading. Cleanup
runs for every step that created data.

The step list is split into blocks in execution order: **Setup**, **Tests**
per group and **Cleanup**. Each row shows the method, the step name with its
URL, the last result and the response time. Untick the box at the start of a
row to skip that step. The row menu, or a right-click, opens the step in the
HTTP client, moves it within its block, adds a cleanup step for it or deletes
it.

### Data flow between steps

A step passes values to later steps with **Save values for later steps**, for
example `po_id` taken from `json:$.id`. Later steps use the value as
`{{po_id}}` in the URL, headers, body or auth. A link icon next to a step name
shows where its input comes from and which steps use its output. The
**Data flow** section of the step details says the same in full sentences.

**Suite checks** below the step list lists problems before you run. Click it
to open the list, and click a step name to select that step:

- A step uses a variable that only a later step provides, or that nothing provides.
- A step creates data but no cleanup step removes it.
- Cleanup steps remove data in the wrong order. **Auto-order cleanup** in the
  **Settings** menu removes dependent data first, in reverse order of creation.
- A step has no assertions.

### Editing a step

Click a step to open its details on the right. They are ordered from what you
need most to what you need least:

1. **Request**: the method and URL, with **Edit request in HTTP client**.
2. **Last run**: the result, and for a failed step what was expected and what
   came back, the saved values and the response body.
3. **Expected result**: the checks, each as field, condition and value, for
   example `status` *equals* `200`. **Use last response** creates checks from
   the last answer.
4. **Save values for later steps**: the extract rules.
5. **Data flow**: which values the step needs and passes on.
6. **Settings**: phase, group, the step a cleanup step removes data of,
   whether the step runs, and the requirement it verifies.

With no step selected, the right column shows the suite description, the last
run and a short guide. Double-click a step, or use **Edit request in HTTP
client**, to open the request in a new HTTP client tab. Variables are filled
from the suite, the project environment and the last run, so you can send the
request from there. **Save** in that tab writes the request back to the step.

Add steps from the project's API collection with **Add step**. The host is
replaced by the folder's `base_url_<folder>` variable, and auth values are
replaced by variables such as `{{token}}`.

### Generating steps with AI

Click **Generate with AI** in the tab toolbar and describe the flow, for example
*"Purchasing: create vendor, create PO, approve, receive goods"*.

For a new suite, **Quick test** is usually faster: it picks the sign-in
request and the endpoints for you.

- **Add steps** appends steps to the suite, in the selected group. The AI
  reuses ids that existing steps already extract.
- **Add missing cleanup** adds cleanup steps for data that is not removed yet.
- **Design new suites** creates complete suites from all API endpoints of the
  project.

The AI receives the endpoint catalog (method, path, name, auth type, query
names, tables and redacted body examples, never auth values). It is asked to
use `{{run_id}}` in created names and codes, and to add a cleanup step for
every step that creates data. Starting from a folder (**Generate Integration
Tests (AI)…**) opens the **Quick test** form with that folder ticked.

### Validating generated steps

An endpoint catalog can be wrong about field names. For example, a scan may
guess `name` where the API expects `nama`. Generated steps are therefore
checked against the real server before you use them:

1. The suite runs against the project's active environment. Cleanup runs as
   usual, so test data is removed.
2. For each failing step, the AI receives the request, the server's status,
   response headers and body, and the source code of the route. The source code
   is the route line, the handler function and the request body type from the
   repository linked to the API folder. Steps that provide the failing step's
   variables are included too, for example the login step that sets a token
   cookie.
3. The AI fixes the steps and the suite runs again, up to 3 rounds.

This happens automatically after **Add steps**, **Add missing cleanup**,
**Design new suites** and **Generate Integration Tests (AI)…**. You can turn it
off with the checkbox in the AI bar, or run it any time with **Validate & fix**
in the toolbar. The suite is locked while it runs. Validation is refused when
the active environment is Production.

The toolbar shows the result: **Validated**, the number of steps that pass, or
**Changed since validation** after you edit the suite. Steps that still fail
are listed with their reason. They can be real API bugs, or need data or
variables the AI could not create. The AI is told never to weaken an assertion
that reveals a real bug.

Variables for accounts the suite creates itself, such as `test_password`, get a
generated value. Real secrets such as `token` or `api_key` are never filled in
by the AI. A step whose `extract` finds no value fails, because later steps
need that value.

### Step results

| Result | Meaning | What to do |
|---|---|---|
| Passed | The request was sent and every assertion held. | Nothing. |
| Failed | The server answered, but not as the step expects: status, body, or a value to extract. | Fix the step (Validate & fix), or fix the API code when the test is right. |
| Error | The request got no answer: connection refused or timeout. | Start the server or check the URL. |
| Blocked | Not sent, because a value it needs is missing. Usually an earlier step failed and did not extract an id or slug. | Fix the earlier failed step; the blocked steps then run. |
| Skipped | Disabled, or nothing to clean because the data was never created. | Nothing. |

A step can also fail because of an earlier failure. For example, a list that
should contain the created record fails when the create step failed.

When a step uses `Bearer {{token}}` and `token` is extracted from
`cookie:<name>`, Tabular also sends the token as that cookie. APIs that read the
session from a cookie then work without changing every step.

### Fixing the API code with AI

Sometimes the test is right and the API is wrong. Examples are a handler that
returns 500, a missing validation, or a wrong status code. Select a failed step
and click **Fix API code with AI…**. You can also use the button next to
**What did not pass** in the report, or the validation banner, to include every
failed step.

1. Tabular creates a separate git worktree on a new branch
   `tabular/fix-<suite>-<time>`. It contains your current working copy,
   including uncommitted changes, because that is what your server runs. Your
   own branch and files are not touched.
2. The AI receives the failing requests, the server's answers, the route,
   handler and request type code, and the full source of those files. Claude
   Code and Gemini CLI may also read the rest of the repository, read-only.
3. The AI answers with exact search-and-replace edits. Each edit must match
   exactly one place, or the AI is asked once more with the current file
   content.
4. **Review code fix** shows the summary and the diff. Choose:
   - **Apply to working copy** writes the change into your repository
     without committing. Restart the API server and run the suite again.
   - **Keep as branch** commits the change on the `tabular/fix-…` branch
     only, to review or merge later in the Git client.
   - **Run cargo check** (or `go build`, `tsc`, `mvn compile`) builds the
     change in the separate branch first.
   - **Discard** removes the worktree and the branch.

The local repository comes from the API folder's **Folder Repository…**
setting. Tabular never commits to your branch and never pushes.

### Running and cleaning up

**Run all** or **Run <group>** shows the number of steps, the steps that change
data, the cleanup steps, the environment and the target servers before
anything is sent. Running against an environment marked Production needs an
extra confirmation. Tabular first checks that every target server accepts
connections. When one does not, nothing is sent and the run reports which
server to start.

- Steps run strictly in order. A step whose variables are missing, because
  the step that provides them failed, is **Blocked** and not sent.
- A failing Setup step blocks the remaining tests. **Stop after first failure**
  in the **Settings** menu does the same for test steps.
- **Cleanup always runs**, also when tests fail or you press **Stop**. A
  cleanup step only runs when the data it removes was actually created. Network
  errors are retried once. Only **Abort** skips cleanup.
- Data that could not be removed is listed as left behind, with its ids.
- When the project has database connections and the steps are linked to
  tables, Tabular then counts the rows that still contain the run id in those
  tables. The query is read-only.

Runs continue in the background when you switch tabs. They appear in the
Background Tasks panel.

### Results and validation evidence

The **Results** view shows the last run from top to bottom:

1. The verdict with a one-sentence summary, and **Open full report** and
   **Export**.
2. **What to fix**: one card per cause, not per step. Each card says who has
   to act and offers one button:

   | Owner | Cause | Button |
   |---|---|---|
   | Environment | Server not reachable or no answer | **Run again** |
   | Environment | Sign-in failed, or 401/403 on a step that expects success | **Check sign-in** |
   | Environment | A `{{variable}}` without a value | **Set** *variable* |
   | API bug | Server error (5xx), or the API reports success but the database check differs | **Fix the API code with AI** |
   | Test | Endpoint not found (404/405), request rejected (400/409/422), cleanup failed | **Fix the test with AI** |
   | Test | Test data left behind after the run | **Open step** |
   | Check | The answer differs from what the step expects; either side may be wrong | **Fix the test with AI** |

   Steps that were not sent because of an earlier failure are listed under
   that failure's card instead of as separate cards.
3. **Details** (open when nothing needs fixing): passed, failed, not sent and
   pass rate, **All steps**, **By group**, **Test data cleanup**, the suite
   description, **Endpoint coverage** and **Unstable steps**.

The same "What to fix" list is in the Markdown, HTML and JSON reports, printed
by `tabular test`, and returned by the MCP tools `run_test_suite` and
`get_test_run` as `findings`.

The **History** view lists earlier runs; **Open report** shows one of them.
Statistics use ISTQB terms and follow the ISO/IEC/IEEE 29119-3 test completion
report:

| Item | Meaning |
|---|---|
| Verdict | PASS, PASS WITH DEVIATIONS (blocked steps or test data left behind), FAIL (below the pass criterion, or a setup step failed) or INCOMPLETE (stopped) |
| Passed, Failed, Error, Blocked, Skipped | Failed means assertions failed; Error means no response |
| Pass rate | Passed divided by executed steps |
| Execution rate | Executed steps divided by planned steps, without disabled steps |
| Pass criterion | Minimum pass rate, 100% unless changed in the **Settings** menu |
| Per group | The same counts for each group |
| Response time | Minimum, average, p50, p90, p95 and maximum |
| Endpoint coverage | API endpoints of the project that a step exercises, and the ones without a test |
| Failures per endpoint | Endpoints that failed most |
| Flaky steps | Steps whose result changed between recent runs |

**Open full report** opens an HTML report you can print to PDF. **Export**
saves HTML, Markdown, JUnit XML or JSON. The report contains validation
evidence in the style of GAMP 5:

- who ran it, on which machine and when;
- the SHA-256 fingerprint of the suite definition that was run;
- expected versus actual results for every step;
- deviations and test data cleanup;
- a traceability matrix from step to endpoint, tables and requirement note;
- a review and approval table for signatures.

Tokens, passwords and other secret values are redacted in results and
reports.

### Command line and CI

```bash
tabular test list [--project <name>] [--json]
tabular test run "Procure to pay" --group Purchasing --junit report.xml --report report.html
```

`run` uses the project's active environment, or `--env <name>`. It refuses a
Production environment unless you pass `--allow-production`. The exit code is
0 for PASS and PASS WITH DEVIATIONS, and 1 otherwise.

#### Portable suite files

A CI machine has no Tabular data directory: no projects, no keychain, no saved
collections. Export the suite once and commit the file:

```bash
tabular test export "Orders" --out tests/api/orders.suite.json
```

The export:

- applies the collection's auth to steps set to *Inherit from Parent*;
- replaces every literal secret with a `{{variable}}`: bearer tokens, Basic
  passwords, API keys, Digest/OAuth/AWS/JWT fields (`auth_token`,
  `basic_password`, `api_key`, `aws_access_key`, `jwt_payload`, …), secret
  headers, query parameters, form rows and top-level JSON body keys
  (`header_authorization`, `param_access_token`, `form_password`,
  `query_api_key`, `body_secret`), and `user:password@` in URLs
  (`url_userinfo`). Two steps with different values get `_2`, `_3`;
- empties suite variables whose names look secret (`token`, `secret`,
  `pass`, `pwd`, `auth`, `jwt`, `bearer`, `key`, `credential`, `signature`, …)
  and prints the names of the other variables it kept as written, so you can
  check them;
- drops request scripts (the suite runner ignores them);
- copies the data set file and the OpenAPI contract next to the output file
  and points the suite at them by file name (so you can keep the data file
  out of git). It never overwrites a different file that is already there;
  inline data rows stay in the suite, and the export says how many and warns
  about secret-looking columns;
- drops the project link, the Quick test setup and the validation state.

It prints the variables (and upload files) CI has to provide. Run the file
with an env file:

```bash
tabular test run --file tests/api/orders.suite.json --env-file .env.ci --junit junit.xml
```

| Option | Meaning |
|---|---|
| `--file <path>` | Run a suite file instead of a saved suite. |
| `--env-file <path>` | `NAME=value` lines (dotenv syntax). Repeatable; a later file wins. |
| `--var-from-env NAME` | Variable `NAME`, read from the environment variable `NAME` of the `tabular` process. Repeatable. Use this or an env file for secrets. |
| `--var NAME=VALUE` | One variable; wins over env files. Repeatable. The value is visible in the process list and shell history, so do not use it for secrets. |
| `--with-saved-connections` | Let database steps use this machine's saved Tabular connections. |
| `--group`, `--report`, `--junit` | As for a saved suite. |

Variables are taken in this order, first wins: `--var` and `--var-from-env`
(the last one on the command line wins between them), then the env files
(a later file wins), then the values in the suite file. Env files are read
strictly: one `NAME=value` per line, `#` comments, an optional `export`
prefix, single or double quotes, Windows line endings. Nothing is expanded:
`$HOME` stays the text `$HOME`. An invalid line stops the run with
"line N of <file> is not valid NAME=value"; the line's content is never
printed.

A portable run reads only the suite file, the env files, the data set and the
contract named in the suite (relative paths are resolved from the suite file's
folder). It does not read or create the Tabular data directory, uses the
default HTTP client settings (no proxy or client certificate from Tabular's
settings; the standard `HTTPS_PROXY` variable still works), saves no run
history and never prints variable values, only how many were read. Steps that
still inherit collection auth, and database steps without
`--with-saved-connections`, stop the run before anything is sent. With
`--with-saved-connections` the suite file chooses the connection and the
`SELECT`, and the steps run as the terminal client `tabular-cli`, so its
Agent Access settings (Blocked, allowlist, access level) apply as for
`tabular query`. When the run stops before the first step, `--junit` and
`--report` are still written; the JUnit file has one `preflight` test case
with the error. `--env`,
`--allow-production` and `--no-db-check` are refused with `--file`: a suite
file has no project and no environment kind, so point it at a non-Production
server yourself.

GitHub Actions example:

```yaml
- name: API tests
  run: tabular test run --file tests/api/orders.suite.json --env-file .env.ci --junit junit.xml
```

Write `.env.ci` in an earlier step from the repository's secrets, or map them
to environment variables and pass `--var-from-env`:

```yaml
- name: API tests
  env:
    API_TOKEN: ${{ secrets.API_TOKEN }}
  run: tabular test run --file tests/api/orders.suite.json --var-from-env API_TOKEN --junit junit.xml
```

Avoid `--var` for secrets: command-line arguments show up in the process
list and in logs.

### Contract tests

Point a suite at an OpenAPI document and every HTTP response is checked
against it (Integration test > Settings > OpenAPI contract…, or
Project > OpenAPI Contract…). In the suite file:

```json
"contract": { "spec_path": "/work/api/openapi.yaml", "enforce": true }
```

- OpenAPI 3.0, 3.1 and Swagger 2.0, in JSON or YAML, up to 20 MB. Local
  `$ref`s (`#/components/...`, `#/definitions/...`) are followed; references
  to other files are not.
- Each response is matched to an operation by method and path. Path templates
  (`/orders/{id}`), server base paths (`servers[].url` with its variables,
  `basePath`) and literal segments that win over templates are understood;
  equal matches go to the operation declared first. When the document has no
  server path, an unknown gateway prefix (`/gw/orders/1` for `/orders/{id}`)
  is skipped and named in the result, but only for templates with at least
  one fixed segment: `/` and `/{tenant}` never match everything.
- Three results are added to the step: `contract:operation` (the operation is
  in the document), `contract:status` (the status is documented: exact, then
  `2XX`, then `default`) and `contract:body` (the body matches the documented
  schema for its media type; JSON schemas use the dialect of the document).
  Failures name the JSON path and the problem, never the values. Required
  properties marked `writeOnly` are not expected in responses. A response
  `$ref` that cannot be followed fails `contract:status`.
- With `enforce` on, a failed contract result fails the step. With it off the
  results are reported as warnings and the step outcome is unchanged.
- The YAML reader is small: block maps and lists, simple flow `[a, b]` and
  `{k: v}`, block scalars, anchors and aliases. It reads every scalar as text
  and types only the values of known schema keywords (`minimum`, `maxLength`,
  `nullable`, `enum`, …); `enum`, `const` and `default` under `type: string`
  stay strings. The collection importer reads documents the same way. A document that uses tags, complex keys or
  multi-line plain scalars may need to be converted to JSON first.

After a run, Results show **Contract coverage**: how many documented
operations exist, which were exercised, which were not, and calls that went to
operations that are not in the contract (shown as warnings). A failed
contract check is listed under "What to fix" as an API problem: fix the API
or update the OpenAPI document. The same section
is in the HTML, Markdown and JSON reports from the app, `tabular test run` and
the MCP `run_test_suite` tool.

### Database steps

Some bugs only show in the data: the response is 200 but a balance is wrong,
an async job wrote twice, or a delete left rows behind. A **database step**
(Add step > Database check, `"kind": "db_query"`) runs one read-only `SELECT`
and checks its result.

```json
{ "id": "balance_after", "kind": "db_query", "phase": "test",
  "db": { "connection_var": "db_main", "wait_until_ms": 5000,
          "sql": "SELECT qty_balance FROM kandang_stocks WHERE kandang_project_id = {{project_id}} AND product_id = {{product_id}} AND deleted_at IS NULL" },
  "assertions": [ { "target": "scalar", "op": "approx", "value": "{{balance_before}} + {{qty_sent}}" } ] }
```

- `connection_var` names a project environment variable whose value is the
  connection name (or id), so the same suite checks Dev in Development and
  Staging in Staging. The run checks every referenced connection with
  `SELECT 1` before the first step.
- `{{variables}}` in the SQL are bound as parameters (`?`, `$1`, `@P1`), never
  pasted into the text. A string literal that contains variables
  (`'%{{code}}%'`) becomes one text parameter. Variables inside quoted
  identifiers are refused.
- Only one `SELECT`/`WITH` statement is accepted, whatever the connection's
  access level. MySQL and PostgreSQL run it in a read-only transaction, SQLite
  with `query_only`; results are limited to 1000 rows and the query to 30 s.
- A connection marked Production is refused unless the run allows Production
  (the confirmation in the Run dialog, or `--allow-production`).
- `wait_until_ms` repeats the query every `poll_ms` (default 250) until all
  checks pass, for data written asynchronously after the response.
- Targets: `row_count`, `scalar` (first column of the first row),
  `cell:<row>.<column>` and `column:<column>` (all values, comma separated).
  `extract` works the same, e.g. `{ "var": "balance_before", "from": "scalar" }`.
- Assertion values may use simple arithmetic with spaces around the operator
  (`{{a}} + {{b}}`). `approx` compares numbers with a tolerance of 0.001, or
  the one given as `"100 +- 0.5"`.

### Concurrent steps

To reproduce a double submit or a race, add `concurrency` to an HTTP step:

```json
"concurrency": { "count": 5, "barrier": true, "rounds": 3 },
"assertions": [
  { "target": "count:status=2xx", "op": "equals", "value": "1" },
  { "target": "any:json:$.message", "op": "contains", "value": "already been received" } ]
```

All requests wait at a barrier and are sent at the same moment (`barrier:
false` sends them one after another as fast as possible). `count` is limited
to 2..50 and `rounds` to 20. Checks run over every response of a round, and the
step passes only when every round passes:

| Target | Meaning |
|---|---|
| `count:status=2xx` | number of 2xx responses (also `409`, `4xx`) |
| `count:json:$.status=success` | number of responses with this JSON value |
| `any:<target>` | at least one response matches |
| `all:<target>` or a plain target | every response matches |

`extract` reads the first successful response; the n-th successful response
also sets `{{var#n}}`. A cleanup step linked to a concurrent step runs once for
every record the burst created. The report lists each response per round.

### Load tests

A burst (above) checks what happens when the same request arrives a few times
at once. A load test measures how an endpoint behaves under steady traffic: it
sends the request from several virtual users for a fixed time and reports
latency percentiles, throughput and errors.

Give a read-only HTTP step a load profile (step panel > **Load profile**):

```json
"load": { "duration_s": 60, "ramp_up_s": 10, "vus": 20, "target_rps": 100 },
"assertions": [
  { "target": "load:p95_ms", "op": "less_than", "value": "300" },
  { "target": "load:error_rate", "op": "less_than", "value": "1" } ]
```

| Field | Limit | Meaning |
|---|---|---|
| `duration_s` | 1..600 | how long requests are sent |
| `ramp_up_s` | 0..duration | virtual users start one after another over this time |
| `vus` | 1..200 | virtual users (parallel senders) |
| `target_rps` | 1..2,000, optional | total requests per second; without it every virtual user sends as fast as the server answers, capped at 2,000 requests per second in total. A virtual user that keeps getting connection errors waits 100 ms, then longer, up to 1 s, before it sends again |

Rules that keep load away from places it does harm:

- **Read-only**: load profiles run only on GET, HEAD and OPTIONS requests. A
  profile on a request that changes data is a check error, and the runner
  refuses it, because cleanup cannot keep up with thousands of records.
- **Never on Production**: Run load test is disabled on a Production
  environment, `tabular test run --load` refuses it even with
  `--allow-production`, and the MCP `run_test_suite` tool refuses Production
  for any suite that has a load step.
- **Never by accident**: an ordinary run skips load steps (Skipped, "Load step:
  use Run load test"). Only **Run load test** in the toolbar (or Project > Run
  Load Test) and `tabular test run --load` run them, after a confirmation that
  shows about how many requests go to which server. Agents over MCP never run
  them.
- **Stop** ends every virtual user: no new request is sent, and requests
  already in flight finish within the client timeout. The result is marked
  "stopped early".

Response bodies of load requests are not kept: only status, latency and
whether the request failed (no response, or status 400 or higher). A load step
can only use `load:` targets:

| Target | Meaning |
|---|---|
| `load:requests` | requests sent |
| `load:rps` | requests per second over the real duration |
| `load:error_rate` | failed requests in percent (0..100) |
| `load:p50_ms`, `load:p95_ms`, `load:p99_ms` | latency percentiles (nearest rank) |
| `load:max_ms` | slowest request |

While the step runs, the step panel charts requests and failures per second
and the p95 latency per second; the chart stays in the result afterwards. The
reports have a **Load** section with the summary, the status codes and up to
120 seconds per step (the JSON report has every second), and JUnit adds the
summary as `<system-out>`.

On the command line, `--load` also runs load steps:

```bash
tabular test run "Catalog" --env Staging --load --junit junit.xml
```

Load in CI hits your staging server: run it on a schedule or by hand, not on
every push.

### Data-driven runs

A suite can run once per row of a data set. Open **Settings > Data set…** in
the suite toolbar (or Project > Test Data Set…), choose a `.csv` or `.json`
file and check the preview. In the suite file:

```json
"data": { "file": "/Users/me/tests/users.csv", "stop_on_failure": true }
```

- Every column becomes a variable (`{{email}}`, `{{password}}`), plus
  `{{iteration}}` (1, 2, …). `{{run_id}}` stays the same for all rows. Row
  values override suite and environment variables of the same name; the
  checks warn about that.
- Each row is a full run: Setup, Test, then Cleanup. Cleanup runs after every
  row, so a failure in row 3 never leaves row 1's data behind.
- **Stop after a failed iteration** (`stop_on_failure`) skips the remaining
  rows once a row has a failed test step. Stop ends the run after the current
  row's cleanup; Abort stops at once and lists the data left behind with the
  row number.
- CSV needs a header row; a UTF-8 BOM is ignored and quoted fields may contain
  commas. A header with more `;` than `,` (European Excel export) is read as
  semicolon-separated. A row with a different number of fields fails with its line number.
  JSON must be an array of objects; numbers and booleans become their text,
  `null` becomes an empty value, nested objects become compact JSON.
- Column names use letters, digits, `_`, `.` and `-` and do not start with a
  digit. `run_id` and `iteration` are reserved.
- Limits: 1000 rows and 10 MB. In the app the file path must be absolute.
- Results, reports and saved runs carry the row number (the JUnit test name
  gets ` [#2]`, the Markdown and HTML step tables an Iteration column), never
  the row values. Every row value of 3 or more characters is replaced by
  `{{column}}` in URLs, response bodies, headers, checks and database samples,
  also in its JSON-escaped and URL-encoded forms, before the result is shown,
  saved, reported, returned over MCP or sent to the AI. AI prompts list the
  column names only.

### Skipping a step

`skip_if` skips a step when a condition holds. The step is not sent, counts as
Skipped and never stops the run; steps that need its extracted values become
Blocked. In the step panel: **Conditions and retry > Skip this step when**.

```json
"skip_if": { "target": "var:env", "op": "equals", "value": "staging" }
```

| Target | Value |
|---|---|
| `var:<name>` | the current value of a variable |
| `step:<id>.outcome` | `passed`, `failed`, `error`, `blocked` or `skipped` of an earlier step |
| `step:<id>.status` | the HTTP status of an earlier step (missing when it got no response) |

All assertion operators work (`equals`, `exists`, `matches`, …). The checks
report a target that is not one of these forms, an unknown step id, and a step
that does not run before this one. A skipped cleanup step whose data was
created is listed as data left behind.

### Retrying a step

`retry` repeats a plain HTTP step:

```json
"retry": { "attempts": 3, "delay_ms": 500, "backoff": 2.0, "on": ["error", "status_5xx"] }
```

- `attempts`: extra attempts, 1 to 10.
- `delay_ms`: wait before the first retry, up to 60 000 ms; `backoff`
  (1.0 to 4.0) multiplies it for every next retry. No delay is longer than
  60 s, and Stop ends the wait at once.
- `on`: `error` (no response: connection error, timeout; the default),
  `status_5xx`, `status_429`, `assertion_failed`.
- The result and the report show how many retries were used.
- Concurrent steps cannot retry, and database steps poll with
  `wait_until_ms` instead. Retrying a `POST`, `PUT`, `PATCH` or `DELETE` after
  a server answer can create duplicate data; the checks warn about it.
- A cleanup step without `retry` keeps its single retry after 300 ms on a
  connection error.

### JSONPath

`json:` targets and extracts accept JSONPath (RFC 9535, without functions).
A path that selects one value (`$.data.id`, `items[0].name`, `a.b.0.c`)
returns that value as before. Any other path returns all matches as a compact
JSON array, for example `[1,2]`; no match means the value is missing.

| Syntax | Meaning |
|---|---|
| `$` | the whole body |
| `.name`, `['name']` | a member |
| `[0]`, `[-1]` | an array element (negative counts from the end) |
| `.*`, `[*]` | every member or element |
| `..name`, `..*` | search at any depth |
| `[1:3]`, `[::2]` | slice (start:end:step) |
| `[0,2]`, `['a','b']` | union |
| `[?@.price < 10]` | filter: `== != < <= > >=`, `&&`, `\|\|`, `!`, parentheses, `@.x` alone tests that `x` exists |

Examples: `json:$.items[*].id` equals `[1,2,3]`;
`json:$.items[?@.status == 'failed']` not exists; `json:$..error` not exists.
Search with `..` stops after 10 000 matches and 128 levels. A path is at most
4096 characters with at most 256 `&&`/`||` terms.

A path that is not valid JSONPath fails its check with
`Invalid JSONPath at position N` (so `not exists` cannot pass by accident), and
the suite lint reports it as an error. Older dotted paths that are not JSONPath,
such as `items[first]`, keep working as before.

### Schema assertions

The operator **matches JSON schema** (`"op": "matches_schema"`) checks a value
against a JSON Schema written in the value field:

```json
{ "target": "json:$", "op": "matches_schema",
  "value": "{\"type\":\"object\",\"required\":[\"id\"],\"properties\":{\"id\":{\"type\":\"integer\"}}}" }
```

- Supported keywords (Draft 2020-12): `type`, `enum`, `const`, `properties`,
  `required`, `additionalProperties`, `patternProperties`, `items`,
  `prefixItems`, `minItems`, `maxItems`, `uniqueItems`, `minLength`,
  `maxLength`, `pattern`, `minimum`, `maximum`, `exclusiveMinimum`,
  `exclusiveMaximum`, `multipleOf`, `minProperties`, `maxProperties`, `allOf`,
  `anyOf`, `oneOf`, `not`, local `$ref` (`#/...`), and `format` for
  `date-time`, `date`, `email` and `uuid`. Other keywords are ignored.
- The schema is used as written; `{{variables}}` are not replaced.
- A failed check shows up to 20 errors as `path: problem`, for example
  `$.id: expected integer, got string`. Messages never contain values from the
  response.
- The check validates the JSON value itself: the string `"7"` does not match
  `{"type":"integer"}`, and a `null` is validated (it matches
  `{"type":["string","null"]}`), not treated as missing.
- A remote `$ref` (a URL) is reported as an error; nesting deeper than 64
  levels stops with "schema nesting too deep", and a schema that needs more
  than 200 000 checks (for example a `$ref` cycle under `anyOf`) stops with
  "schema too complex".

### Data checks (Data Health)

A data check is a query that should return **no rows**; every row is
evidence of broken data. Suites test the code on Staging, data checks guard
the data on Production. Open them with Project > Data Health.

- Each check has a name, the rule it guards, a severity (Critical, Warning,
  Info), a connection variable, the SQL and an optional number of tolerated
  rows. The same read-only gate as database steps applies, so checks are safe
  on Production without `--allow-production`.
- The panel shows the last status, the number of rows and the trend since the
  previous run, opens the query in a new tab to see the rows, and can run all
  checks daily at a set time while Tabular is open (a notice appears when a
  healthy check starts failing).
- Generate with AI turns a business rule into a SQL check using the schema of
  the connection; you review it before it is saved.
- A project shared through Team Sync shares its checks. The schedule stays
  personal: each teammate chooses their own time and environment. The newest
  edit of the check list wins; a pull never deletes a local check set.
- "Add stock checks" adds five MySQL checks from the VOLTUNES stock audit:
  duplicate receipts per document, balance vs transactions, active stock-outs
  of deleted stock-ins, stock-ins used beyond their quantity, and negative
  balances. Adjust them to your schema.

```bash
tabular check list --project VOLTUNES
tabular check seed --project VOLTUNES --preset voltunes-stock
tabular check run --project VOLTUNES --env Production --report health.html --junit health.xml
```

`check run` exits with 1 when a Critical check fails or cannot run.

### Shared with your team

The suites of a project shared through Team Sync are sent to your teammates
with the project:

- Values of secret variables (names with token, password, secret, api key,
  cookie, session, and `login_password`) are sent empty. Each teammate fills
  them in; a pull keeps the values already on your machine.
- A suite with a literal secret in a step (a bearer token, a basic-auth
  password, an API key or a credential header that is not a `{{variable}}`)
  is not shared at all. A notice names the suite: move the secret into a
  variable and it is shared on the next sync. The other suites still sync.
- A data set read from a file stays on your machine (the path is local); inline
  rows are shared unless a column name looks like a secret, which blocks the
  suite the same way.
- The newest edit of a suite wins. A teammate's clock that is more than a day
  ahead counts as now, so it cannot block your edits. A pull never deletes a
  suite.

### Storage

| What | Where |
|---|---|
| Suites | `{app data}/http_tests/<suite id>.json` |
| Run history (last 50 per suite) | `{app data}/http_tests/runs/<suite id>/<run id>.json` |
| Data checks per project | `{app data}/data_checks/<project id>.json` |
| Data check runs (last 100 per project) | `{app data}/data_checks/runs/<project id>/<run id>.json` |

Assertions and extracts use `status`, `time_ms`, `body`, `header:<Name>`,
`cookie:<name>` (a value from `Set-Cookie`) or `json:$.path.to[0].field`. For an
API that returns its token in a cookie, extract it with `cookie:<name>` and send
it with a `Cookie: <name>={{token}}` header. Assertions use `equals`, `not_equals`, `contains`,
`not_contains`, `exists`, `not_exists`, `less_than`, `greater_than` or `matches`
(regular expression).

## Authentication

### OAuth 2.0 sign-in

Pick **OAuth 2.0** with the grant **Authorization Code (PKCE)** in the Auth tab
of a request, or in **Edit Auth…** of a folder or collection. Fill in the Auth
URL, Token URL, Client ID, Scope and, for confidential clients, the Client
Secret. **Get New Access Token** (or Tools > Get OAuth 2.0 Token) opens the
provider's sign-in page in your browser and waits up to 180 seconds for the
callback; **Cancel** stops it.

- The callback URL defaults to `http://127.0.0.1:8765/callback`. Register this
  exact redirect URI with the provider. Only loopback addresses
  (`127.0.0.1`, `[::1]`, `localhost`) are accepted; port `0` picks a free port.
- PKCE (S256) is on by default. Turn off **Use PKCE (S256)** only for a
  provider that rejects it.
- The `state` value is checked; a callback with another state, or an `error`
  from the provider, ends the sign-in with the provider's description.
- Tokens refresh automatically: 30 seconds before the access token expires,
  and once when the server answers 401. A failed refresh does not send the
  request and says "Sign in again". **Refresh Now** and **Clear Tokens** are in
  the editor.
- New tokens are written to where the auth lives: the request, or the folder or
  collection it inherits from. Refresh tokens, and access tokens from a
  browser sign-in, are kept in the secret store; collection files only hold a
  placeholder.
- Browser sign-in is not available on iPad; paste an access token instead.

### JWT keys

JWT Bearer signs with HS256/384/512 (a shared secret) or RS256/384/512 and
ES256/384 (a private key). For RS* and ES*, paste the private key in PEM form
or use **Load from File…** (up to 64 KB). The optional **Key ID (kid)** is
added to the JWT header.

- Supported: PKCS#8 (`-----BEGIN PRIVATE KEY-----`) for RSA and EC, and
  PKCS#1 (`-----BEGIN RSA PRIVATE KEY-----`) for RSA.
- SEC1 EC keys (`-----BEGIN EC PRIVATE KEY-----`) must be converted:
  `openssl pkcs8 -topk8 -nocrypt -in key.pem`.
- Encrypted private keys are not supported; decrypt the key first.
- ES256 needs a P-256 key and ES384 a P-384 key.

### Copy as Code

**Copy as Code** writes the request for cURL, Python (`requests`), JavaScript
(`fetch`), Node.js (`axios`), Go, PHP (cURL) and Rust (`reqwest`), for every
auth type:

| Auth | cURL | Python | PHP | JavaScript, Node.js, Go, Rust |
|---|---|---|---|---|
| Digest | `--digest -u` | `HTTPDigestAuth` | `CURLAUTH_DIGEST` | request without auth and a comment naming a library (`digest-fetch`, `github.com/icholy/digest`, `diqwest`) |
| NTLM | `--ntlm -u 'DOMAIN\user:pass'` | `requests_ntlm.HttpNtlmAuth` | `CURLAUTH_NTLM` | same pattern (`httpntlm`, `github.com/Azure/go-ntlmssp`; Rust: use curl) |
| AWS Signature v4 | `--aws-sigv4` | signed headers | signed headers | signed headers |
| OAuth 1.0 | signed `Authorization` header | same | same | same |
| OAuth 2.0 without a token | `ACCESS_TOKEN=$(curl ... \| jq -r .access_token)` | `os.environ["ACCESS_TOKEN"]` | `getenv('ACCESS_TOKEN')` | `process.env` / `os.Getenv` / `std::env::var` (browser JavaScript: paste the token) |

Signed headers (AWS, OAuth 1.0) are computed when the dialog opens and carry a
comment with the signing time: AWS signatures expire after 15 minutes, so
export again for a fresh one.

Secrets (tokens, passwords, keys) are replaced with `YOUR_...` placeholders
unless you tick **Include secrets**; the code says which one it contains.

File bodies are written in every language: binary bodies and multipart file
parts read the file from its path. Browser JavaScript cannot read local paths,
so it keeps a note to pick the file with `<input type=file>`.

## GraphQL

Choose the **GraphQL** body type. The body panel then has two editors:

- **Query** (top): the GraphQL document. Syntax is highlighted.
- **Variables** (bottom, drag the line between them to resize): a JSON object.
  It shows Valid JSON or Invalid JSON while you type. Leave it empty to send
  `{}`.

The toolbar has an **Operation name** field for documents with more than one
operation. Tabular builds the body for you when the request is sent:
`{"query": ..., "variables": ..., "operationName": ...}` with
`Content-Type: application/json`. `operationName` is left out when the field
is empty.

`{{variable}}` placeholders from the environment, the session or a suite work
in the query, the variables and the operation name. They are filled in first;
the variables JSON is checked after that, so `{"id": {{user_id}}}` is fine.
If the variables are still not valid JSON, the request is not sent and the
response panel shows "GraphQL variables are not valid JSON: ..." with the
position of the error.

Requests saved by older versions kept the whole JSON body (or only the query,
for Postman imports) in the raw body. They open with the query and the
variables split into the two editors, and they send the same JSON as before.
Postman and Insomnia imports keep the variables; Postman export writes both.

### Schema and autocomplete

**Fetch Schema** (or Tools > Fetch GraphQL Schema) runs the standard
introspection query against the request's URL with its headers, auth,
environment and client settings. The status next to the button shows
"Schema: N types" or the reason it failed. The schema is fetched only when you
click, in the background, and is kept in memory for this tab only: it is not
saved, not synced and not sent to the AI. Fetch again after the server changes.

With a schema loaded, the query editor suggests:

- fields of the type at the cursor, with their arguments and return type
  (deprecated fields last), plus `__typename` and `... on` for interfaces and
  unions;
- argument names inside `( )`;
- type names after `... on` and `fragment Name on`;
- `query`, `mutation`, `subscription` and `fragment` at the top level.

Suggestions open while you type a name, `{` or `(`, and with Ctrl+Space. Use
Up/Down to move, Enter or Tab to insert, and Esc to close. Cmd+Enter still
sends the request. Nothing is suggested inside strings or comments.

**Schema Explorer** opens a panel next to the editors with the root types first
and then every other type. Filter by type or field name, expand a type to see
its fields and their types, and click a field to insert its name at the cursor.

### When introspection is disabled

Many production servers turn introspection off. Fetch Schema then shows
"Schema not available: " with the server's message (or "the server did not
return JSON" for an HTML error page). The editors keep working without
suggestions, and sending is not affected. Fetch the schema from a development
or staging environment of the same API instead: switch the environment, click
Fetch Schema, and switch back. Loading a schema from an SDL file
(`schema.graphql`) is not supported yet.

## WebSocket and Server-Sent Events

A request tab can also hold a WebSocket or a Server-Sent Events (SSE) stream.
Pick **WebSocket** or **Server-Sent Events** at the bottom of the method menu
in the URL bar, or use Tools > New WebSocket Request / New Server-Sent Events
Request. The method shows as WS or SSE, and the request is saved in the
collection, synced and restored with the session like any other request. The
live connection and its messages are not restored.

**Connect** (or Cmd+Enter) opens the connection with the request's URL, query
parameters, headers, auth, environment and cookies. **Disconnect** closes it;
closing the tab, switching the kind or opening another request in the tab also
closes it. Connecting to a Production environment asks first, once per
connection.

### WebSocket

`http://` and `https://` URLs are changed to `ws://` and `wss://`. Write a
message in the **Message** tab (Text or JSON, `{{variables}}` allowed) and
click **Send**, or press Cmd+Enter while typing. The panel on the right lists
every sent and received message with its time and size; binary messages show
a hex preview. Tools > Disconnect Stream closes the connection of the active
tab.

### Server-Sent Events

The stream is opened with a GET and `Accept: text/event-stream`. Each event
shows its type, id and data. The request timeout from HTTP Client settings does
not apply to an open stream; only the connect timeout does. After the stream
closes, **Reconnect** opens it again and sends the last event id as
`Last-Event-ID`.

### The message log

Click a row to see the whole message (JSON is formatted) and copy it. Filter
the log by text, event type or id, clear it, or turn Auto-scroll off. The log
keeps the newest 2,000 messages per tab and says how many older ones were
dropped; each message keeps at most 1 MB of text. The log lives in memory only:
it is never saved, synced or sent to the AI.

### Limits

- Proxy settings and client certificates do not apply to WebSocket
  connections. "Verify TLS" per host does.
- Auth that needs a handshake or a signed request (Digest, NTLM, AWS
  Signature, OAuth 1.0, and OAuth 2.0 without an access token) is not
  supported for WebSocket and SSE; the connection is refused before it opens.
  Use a bearer token, an API key header or a custom header instead.
- Binary messages cannot be sent from the composer yet, and sub-protocols such
  as Socket.IO, STOMP or graphql-ws are not built in.
- gRPC is planned separately.
- Copy as Code exports a `websocat` command (WebSocket) or `curl -N` (SSE) on
  the cURL tab.

## Client settings, cookies and timing

Every request sent from an HTTP tab, a test suite, the Quick test or the
`tabular test` command goes through one client built from
**Preferences > HTTP Client** (Tools > HTTP Client Settings…). The settings
are stored in `<data dir>/http_client.json`; the proxy password is kept in the
secret store, never in that file.

| Setting | Default | Notes |
|---|---|---|
| Timeout (seconds) | 30 | Whole request. 0 waits forever. A request that runs out ends with "Request timed out after N s". |
| Connect timeout (seconds) | 10 | Opening the connection only. |
| Follow redirects / Maximum redirects | on / 10 | Off returns the 3xx response itself. Over the limit ends with "Too many redirects". |
| Proxy | off | `http://` or `https://` proxy with optional username and password, plus "Bypass proxy for" (comma-separated hosts, `NO_PROXY` syntax). A sign-in written in the URL (`http://user:pass@proxy:3128`) is moved into the Username and Password fields on Save. |
| Hosts | none | One row per host pattern: verify the TLS certificate or not, and a client certificate and key. `api.example.com` matches that host only; `*.example.com` matches its subdomains but not `example.com` itself. Case and port are ignored. The first matching row wins. A redirect to a host with different TLS settings is stopped with an error instead of being followed. |
| Keep cookies after restart | off | Stores each collection's persistent cookies in the secret store. |

### Cookies

Each collection has its own cookie jar; requests outside a collection share one
more jar. Cookies follow RFC 6265: a cookie set by one host is not sent to
another, `Secure` cookies are sent over `https://` only, and expired cookies
are dropped. The **Cookies** tab of a response lists the cookies that response
set (values hidden until you reveal them). **Tools > Manage Cookies…** shows
every jar, deletes single cookies or clears a whole jar. Deleting also removes
the cookie from the secret store, even when "Keep cookies after restart" is off,
and turning that setting off deletes the stored jars.

Integration-test suites do not use the jar. They keep passing cookies with
`cookie:<name>` extracts, so every run starts from the same state.

### Timing

Hover the time of a response to see:

- **DNS lookup**: empty when the host is an IP address. Through a proxy it is
  the lookup of the proxy's name.
- **Connect + TLS**: opening the TCP connection and the TLS handshake. They are
  measured together.
- **Waiting (TTFB)**: from the ready connection to the first response header.
- **Download**: reading the body. A timeout while reading the body also reports
  "Request timed out after N s".

For Digest, NTLM and OAuth 2.0 token requests, the breakdown shows the last
connection.

### Response size

Tabular reads at most 50 MB of a response body. A larger body is cut there and
the response shows "Truncated at 50 MB". Image, PDF and `application/octet-stream`
bodies keep their raw bytes; the Body tab shows only the first 64 KB as text, and
Save response body writes the raw bytes.

### Limits

- SOCKS proxies and the system proxy settings are not supported. Proxy
  environment variables (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`) still apply
  when no proxy is set in Preferences.
- Client certificates must be PEM files with an unencrypted key; PKCS#12
  (`.p12`/`.pfx`) is not read. Convert one with
  `openssl pkcs12 -in client.p12 -out client.pem -nodes`, then choose that one
  file as both the certificate and the key (it is read once).
- Connect and TLS times are measured together.
- Suites do not use the cookie jar.

## Variables and request scripts

### Dynamic variables

Any field of a request (URL, params, headers, body, auth) can use these
placeholders. Each occurrence gets a fresh value when the request is sent; a
variable of your own with the same name wins. In a concurrent suite step the
request is filled in once, so every request of one burst shares the same
value. Database steps bind a dynamic value as a parameter, like any other
variable. The SQL editor does not expand them.

| Placeholder | Value |
|---|---|
| `{{$uuid}}`, `{{$guid}}`, `{{$randomUUID}}` | Random UUID v4 |
| `{{$timestamp}}` | Unix time in seconds |
| `{{$timestampMs}}` | Unix time in milliseconds |
| `{{$isoTimestamp}}` | Current UTC time, ISO 8601 (`2026-12-18T09:30:00.000Z`) |
| `{{$randomInt}}` | Random integer 0-1000 |
| `{{$randomString}}` | 16 random letters and digits |
| `{{$randomEmail}}` | `user_<8 characters>@example.com` |

### Scripts tab

The **Scripts** tab of a request has three lists. They are saved with the
request and synced with it.

- **Before send**: set variables right before sending. The value is a template
  (`{{$uuid}}`, `order-{{id}}`); later rows may use earlier ones, so one
  `{{$uuid}}` can be reused across the whole request.
- **Save from response**: store a value from the response as a variable, with
  the same syntax as suite extracts: `json:$.token`, `header:Location`,
  `cookie:session`, `status`, `body`.
- **Checks**: the same checks as suite assertions. The **Checks** tab of the
  response lists each check with its actual value and the variables that were
  saved; its badge counts failures. A value that could not be found counts as a
  failed check and keeps the old value of the variable.

Nothing runs when the request fails (no response). There is no JavaScript
engine; see ADR 0016. A script saved by a newer version of Tabular that this
version cannot read is kept unchanged (also through sync), does not run, and
cannot be edited here.

### Session variables

Values from "Before send" and "Save from response" become **session variables**
of the request's collection and the active environment (requests outside a
collection share one more set per project). Switching the project environment
or the API environment (for example from Development to Production) switches to
another set, so a token saved against Development is never sent to Production;
switching back brings the Development values back.
Every request in that collection can use them, for example a login request that
saves `token` from `json:$.token`, then `Bearer {{token}}` in the other requests.
A session variable overrides a project environment variable with the same name.

Session variables live in memory only: they are never written to disk, the
session file or sync, and never sent to the AI. They are gone when Tabular
closes; put fixed values in the project environment instead.

The **Variables** button in the URL bar (also **Tools > Show HTTP Variables**)
lists the session, environment and dynamic variables; click a name to copy
`{{name}}`. Values with names such as `token` or `password` are masked. Remove a
single session variable there, or clear them all with **Clear Session
Variables** (also **Tools > Clear HTTP Session Variables**).

Integration-test suites ignore request scripts. A step keeps its own extracts
and checks, so a request copied into a suite does not run its script twice.

## Response history, diff and preview

### History

The **History** tab of a response lists the last 20 responses of the request,
newest first, with when it arrived, the status, the time and the size. Click a
row to show that response in Body, Headers and Raw; a banner says which
response you are looking at, and **Back to Latest** returns to the newest one.

- Responses of a saved request are stored in `<data dir>/http_history/<request
  id>.json`, readable only by your user account. Before a response is stored:
  - header values that carry secrets and `Set-Cookie` values are masked, and
    URL-shaped header values such as `Location` lose their secret query and
    fragment values;
  - the URL loses its password and secret query and fragment values
    (`token`, `code`, `signature`, `key`, `#access_token=`, …);
  - an error message keeps no URL query at all;
  - in a JSON body, values under keys such as `token`, `password`, `secret`,
    `key`, `pin` or `otp` are masked, and URLs in string values are masked the
    same way as the request URL;
  - any other body (form-encoded, plain text, HTML, JSON that is cut off or
    does not parse) has JWTs, `Bearer` tokens, `name=value` pairs with a
    secret name and `"name": "value"` pairs with a secret name masked.

  Bodies over 1 MB are cut at 1 MB. The response shown in the tab itself is not
  masked.
- Responses of an unsaved request stay in memory until the tab closes.
- Integration test step tabs do not record history.
- The History tab is also there before the first response and after a failed
  send.
- **Clear History** deletes the stored responses of the request after you
  confirm. Deleting a request, folder or collection deletes its history too,
  and at startup history files of requests that no longer exist (older than 7
  days) are removed.
- If the history file cannot be read, the History tab says so and offers
  **Clear History** or **Move Aside** (renames the file to `.corrupt`); until
  then new responses are not recorded. A failed write shows an error.
- While you look at an older response, the status, time, size, Copy and Save
  buttons refer to that response.

### Compare two responses

Check two rows and click **Compare**, or check one row and click **Compare
with Latest**. Tools > **Compare Last Two Responses** compares the two newest
responses of the active request.

The Compare Responses window shows whether the status changed, then the
headers and the body as removed (`-`) and added (`+`) lines. Header names are
compared without case. JSON bodies are compared with their keys sorted, so a
server that returns the same keys in a different order shows no change. Runs of
more than 6 unchanged lines are folded; **Show only changes** folds all of
them. When the changed part is too large for a precise line diff, the window
says so and shows every old line as removed and every new line as added. Lines
longer than 2,000 characters are shortened.

### JSON tree

When the body is JSON (up to 10 MB), the Body tab offers **Text | Tree**. The
tree opens with the first level shown; opening a node shows its children
closed. **Expand All** and **Collapse All** change every node. The search
field highlights matching keys and values and the objects and arrays that
contain them, and the right-click menu of a row copies its path
(`$.items[0].id`) or its full value. To keep the app responsive the tree
shows at most 5,000 rows at a time, 1,000 children per node and 300
characters per value; nesting deeper than 64 levels shows `…`. Use the Text
view for those parts.

### Preview

Images (PNG, JPEG, GIF, WebP, BMP, ICO) and SVG show in **Preview**, decoded
in the background, with **Fit** and **100%** sizes. An image that cannot be
decoded shows the decoder's error. An SVG never loads files from your disk;
only images embedded as `data:` URLs are drawn.

For HTML, Preview shows the text of the page (scripts and styles removed).
Tabular does not render HTML itself. **Open in Browser** writes the response to
`<data dir>/http_preview/` (readable only by you, emptied at startup) and opens
it in your default browser, where the page's scripts run; nothing opens until
you click it.

## Import and export

The **+** menu of the APIs sidebar imports a file as a new collection:

- **Import OpenAPI / Swagger…**: an OpenAPI 3 or Swagger 2 spec, JSON or YAML.
  Each tag becomes a folder, each operation a request with its path template,
  query and header parameters, and a JSON body sampled from the schema. The
  first server is the base URL; a spec without a server, or with a relative one
  such as `/v1`, uses `{{base_url}}` (set it in the project environment). The
  security schemes become the collection auth, with empty values: specs never
  hold secrets.
- **Import OpenAPI from URL…**: the same, downloaded with your HTTP client
  settings (proxy, TLS).
- **Import Insomnia…**: Insomnia v4 JSON exports and v5 YAML collections,
  with folders, bodies, auth and environments. `{{ _.name }}` becomes
  `{{name}}`.
- **Import HAR…**: requests recorded by a browser or a proxy, one folder per
  host. Identical requests are imported once and at most 5,000 are read.
- **Import Postman**, **Import Yaak** and **Import Flexurio NoCode** work as
  before. A Postman collection now keeps its collection and folder auth, and a
  request without its own auth inherits it.

**Tools > Import API Collection…** opens one picker for every format and
detects which one the file is.

An import never replaces a collection: when the name is taken, the new one is
called "Pets (2)", "Pets (3)" and so on. Files are read, parsed and saved in the
background.

### What is not imported

- **Secrets.** Tokens, passwords, API key values and client secrets in the
  file are left empty, and a notice says how many; references such as
  `{{token}}` stay. Enter the values in the collection auth or a project
  environment.
- OpenAPI cookie parameters (use the cookie jar) and `TRACE` operations.
- `$ref` to other files or URLs: bundle the spec first (`redocly bundle` or
  `swagger-cli bundle`).
- YAML that the built-in reader cannot parse (multi-line plain scalars, tags):
  export the spec as JSON.
- Insomnia template tags (`{% ... %}`) stay as text; cookie jars, specs, unit
  tests, gRPC and WebSocket requests are skipped and counted.
- HAR `Cookie` and `Authorization` headers, HTTP/2 pseudo-headers
  (`:authority`), `Host`, `Content-Length`, and non-HTTP URLs such as `data:`.

### Re-sync from OpenAPI

A collection imported from an OpenAPI spec remembers the file or URL. Its
context menu has **Re-sync from OpenAPI**: Tabular reads the spec again and, if
it changed, shows a summary such as `Add 3, update 5, move 1 to "Removed from
spec"` before writing anything. Operations are matched by method and path.
Your request names, auth, scripts, header and parameter values, bodies and a
changed host are kept; parameters the spec adds are appended. Operations no
longer in the spec move to the folder **Removed from spec** and are never
deleted. Requests you added yourself are not touched.

### Export

The collection context menu has **Export as Postman v2.1…** and **Export as
OpenAPI 3…**.

- Postman export writes folders, requests, headers, parameters, bodies and auth
  in the keys Postman reads. Credentials are left empty unless you tick
  **Include credentials (tokens, passwords, keys)**.
- OpenAPI export writes one operation per method and path (the request's path
  template, or the URL path with `{{id}}` as `{id}`), the request's folder as
  its tag, query and header parameters, the body as an example, and the auth
  types as security schemes. It never writes credentials. A second request with
  the same method and path is left out and listed in `info.x-tabular-skipped`.

## Mock server

The mock server answers your app's requests from the examples saved on a
collection, so a frontend or mobile app can run before the backend exists.

### Examples

Each collection request can keep **examples**: a status, headers and a body.

- **Save response as example**: after you send a request that is saved in a
  collection, the save button in the response bar stores the response as an
  example. The name starts as the status (`200 OK`); tick **Use as default** to
  make it the answer the mock gives when the caller does not pick one. The first
  example of a request is the default.
- `Set-Cookie`, `Cookie`, `Authorization`, `Proxy-Authorization` and headers
  whose names look secret (`X-Api-Key`, `X-Auth-Token`, anything with `token`,
  `secret`, `password` or `key`) are not saved.
- **OpenAPI import** fills examples from the spec: `example` and `examples` of
  each response, or a sample built from the response schema. The first 2xx
  response is the default. **Re-sync from OpenAPI** gives spec examples only to
  requests that have none, so your own examples are never replaced.
- Examples are part of the collection: they are saved with it and synced like
  the rest of the request (inside the encrypted body).

### Starting it

Open the mock from **Tools > Mock Server** (the active project's collection),
the command palette (`HTTP: Mock Server`), or the context menu of a collection
in the APIs sidebar. The tab shows every route with its examples, requests that
are not served, and a log of the last 500 requests.

- The server never starts by itself. Press **Start**; a tab restored after a
  restart is stopped.
- It listens on `127.0.0.1` only, port 4010 by default. **Allow other devices
  on the network** listens on all interfaces and shows "Anyone on your network
  can read these responses". This choice is never remembered.
- Closing the tab or quitting Tabular stops the server.
- Changes to the collection (a new example, an edited URL) apply within a
  second without a restart. **CORS** and **Delay (ms)** also apply while it
  runs.

### Route matching

- A request's path comes from its route template (`/users/{id}`, generated or
  imported), or from its URL path without the host and a leading
  `{{base_url}}`. When the URL has a longer path ending in the route, such as
  `/v1/users/{id}` from a spec server URL, the URL path is used.
- `{id}`, `{{id}}`, `:id` and `<id>` match any single segment. Matching ignores
  case, a trailing slash, doubled slashes and the query string, and decodes
  `%XX` escapes.
- When several routes match, the one with more literal segments wins
  (`/users/me` before `/users/{id}`), then the one whose first literal segment
  comes earlier, then collection order. A second request with the same method
  and path is not served and is listed under "requests not served".
- `HEAD` uses the `GET` route when there is no `HEAD` request.

### Picking an example

1. The `X-Mock-Example: <name>` header or the `?__example=<name>` query
   parameter picks an example by name (case does not matter).
2. Otherwise `X-Mock-Status: <code>` picks the first example with that status.
3. Otherwise the default example, else the first one.

A route without examples answers `501` with
`{"error": "No example saved for GET /users/{id}", "hint": "Send the request in Tabular and use Save as Example"}`.
An unknown path answers `404` with up to ten similar routes; a known path with
another method answers `405` with an `Allow` header. Request bodies over 10 MB
answer `413`.

The answer uses the example's status, headers and body. Without a
`Content-Type` header in the example, it is `application/json` when the body is
JSON and `text/plain; charset=utf-8` otherwise. `Content-Length`,
`Content-Encoding` and connection headers from the example are not sent.

### CORS

CORS is on by default, so a web app on another port can call the mock:

- `Access-Control-Allow-Origin` repeats the caller's `Origin` only when that
  page runs on `localhost`, `127.0.0.1` or `[::1]` (any port), and is `*` when
  there is no `Origin`. Other websites get no CORS header, so they cannot read
  your saved examples. With **Allow other devices on the network** (or a
  non-loopback `--host`) any `Origin` is repeated. Every answer has
  `Vary: Origin`; `Access-Control-Allow-Credentials` is never sent.
- Requests whose `Host` header is not `localhost`, `127.0.0.1` or `[::1]`
  (any port) are answered `421` unless network access is on. This blocks DNS
  rebinding.
- A preflight `OPTIONS` request for a known path answers `204` with
  `Access-Control-Allow-Methods` (the methods of that path) and
  `Access-Control-Allow-Headers` (the headers the browser asked for).

Untick **CORS** to send none of these.

### Command line

```bash
tabular mock "Shop API"                 # collection name or id, or a project name or id
tabular mock Shop --port 4011 --no-cors
tabular mock Shop --host 0.0.0.0        # other devices on the network; prints a warning
```

The command prints the URL and one line per request
(`GET /users/1 -> 200 (200 OK)`) and stops with Ctrl+C.

## API documentation

**Project > API Documentation…** (or "Project: API Documentation" in the
command palette, or **Generate Documentation…** in a collection's context menu
in the APIs sidebar) writes readable documentation from what Tabular already
holds about the API.

### What goes in

- The project's API collection (or any collection you pick): folders in
  collection order, then the requests in each folder. Each endpoint shows its
  method and path (the route template, else the path of the URL), name,
  description, URL, auth type, query parameters, headers, request body, saved
  example responses, linked tables and the route's source location.
- **Business flows** found by AI from the repository (Project > Quick Test from
  Repository). Each step links to its endpoint. Untick **Include business
  flows** to leave them out.
- **Saved example responses** (see [Mock server](#mock-server)). Bodies longer
  than 16 KB are cut, with the total size noted. Untick **Include saved example
  responses** to leave them out.
- One **project environment**. `{{name}}` in URLs is replaced by the value of a
  non-secret variable. Secret and unknown variables stay as `{{name}}` and are
  listed in the Variables table as "secret" or "not set".

### What is never printed

- Auth values. Only the type is shown, such as "Bearer token", "Basic",
  "API key in header `X-Api-Key`" or "Inherited from folder 'Shop': Bearer token".
- Values of the `Authorization`, `Proxy-Authorization`, `Cookie` and
  `Set-Cookie` headers, and of any header or parameter whose name looks secret
  (`token`, `password`, `secret`, `api_key`, `key`, `sig`, `signature`,
  `X-Amz-Signature`, `jwt`, `sid`, `session`, …). They print as `<redacted>`.
  `Bearer …` and `Basic …` values, and values that look like a JWT
  (`eyJ….….…`), print as `<redacted>` under any name, also in query
  parameters and bodies.
- In JSON bodies and examples, values under a secret-looking key, at any depth.
  Other bodies are scanned for `key=value`, `"key": "value"` and
  `<key>value</key>`. A value that is only a `{{variable}}` stays, because it
  holds no secret.
- Passwords in URLs (`https://user:pass@host` becomes
  `https://user:<redacted>@host`) and secret-looking query parameters.
- Local file paths of file bodies and multipart parts: only the file name.
- Secret environment values. Tabular does not read the keychain to make the
  document.

Example response headers other than `Content-Type` are not printed.

### Formats

- **Preview** opens the document as Markdown in a tab.
- **Export…** saves one of:
  - **HTML**: one file with a table of contents and method badges, inline CSS,
    no JavaScript and nothing loaded from the network. It follows the light or
    dark system theme and prints cleanly.
  - **Markdown** (CommonMark with tables).
  - **PDF**: cover page, then the same chapters. Characters outside Latin-1 print
    as `?`.
  - **JSON**: the document model, for your own tooling.

A collection without requests gives a short document that says "This
collection has no requests yet."

### Command line

```bash
tabular docs Shop --out api.html                      # project name or id
tabular docs Shop --env Staging --out docs/api.md     # fill {{variables}} from Staging
tabular docs Shop --workspace "Shop API v2" --out api.pdf
tabular docs Shop --no-examples --no-flows --out api.json
```

The format follows the extension of `--out`. The command prints
`Wrote <file> (<n> endpoints)`. The exit code is 1 when the project, the
collection or the environment is not found, or the file cannot be written.
