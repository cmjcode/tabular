# Security Audit

Security Audit checks a project's databases, REST API and source code for security and
governance problems, and writes a report you can hand to a reviewer. Open it from
**Project > Security Audit** (or the command palette: "Project: Security Audit"), run it in a
terminal or CI with `tabular audit`, or let an agent call the MCP tool `run_security_audit`.

Every check is read-only. Fixed rules decide the verdict. When you turn on **AI review**, the AI
assistant you configured reviews the rule findings, proposes further ones, and can read your source
code from a private copy of the last commit. Its proposals are listed separately and never change
the verdict.

## Scopes

| Scope | What is read | What is sent |
|---|---|---|
| Databases | Catalog views of each connection of the project (users, grants, settings, table and column names) with read-only statements, at most 5,000 columns per connection | Nothing besides those statements |
| REST API | The project's saved requests | Only saved `GET` and `HEAD` requests, once with and once without credentials, at most 200 per run |
| Source code | The files of the project's local repository folders (at most 5 repositories, 20,000 files, 1 MB per file) | Nothing |
| Active API (off by default) | The project's saved requests and integration test suites, with two test accounts | Crafted requests (see "Active API tests"), at most 300 per run, never to Production |

The repository folders come from the project's repository setup (Project > Set Up from Git Folder)
and from the HTTP API folders of the project that point at a local git checkout. A project that
only knows a repository URL is listed under "Not checked".

## What is checked

### Databases

| ID | Check | Severity | Reference |
|---|---|---|---|
| DB-TRN-001 | Remote connection without encryption | High on Production, else Medium | Encryption in transit |
| DB-TRN-002 | TLS without server certificate verification | Medium | Encryption in transit |
| DB-TRN-003 | SSH tunnel accepts unknown host keys | Medium | Host authenticity |
| DB-ACC-001 | Connection uses a superuser account | High on Production, else Medium | Least privilege |
| DB-ACC-002 | Many superuser accounts can log in | Medium | Least privilege |
| DB-ACC-003 | Account can log in from any host | Medium | Network exposure |
| DB-ACC-004 | Account with an empty password | Critical | Authentication |
| DB-ACC-005 | Tables granted to PUBLIC | Medium | Least privilege |
| DB-ACC-006 | Default sa login is enabled | Medium | Default accounts |
| DB-ACC-007 | Remote server without a password | High | Authentication |
| DB-CFG-001 | Server accepts unencrypted connections | Medium | Encryption in transit |
| DB-CFG-002 | Weak password hashing on the server | Medium | Credential storage |
| DB-CFG-003 | Dangerous server feature is enabled | High | Attack surface |
| DB-CFG-004 | Connections are not logged on Production | Low | Audit logging |
| DB-SEN-001 | Column looks like it stores a secret in plain text | Medium | Credential storage |
| DB-SEN-002 | Table holds personal data | Info | Data classification |
| DB-GOV-001 | Tables without a primary key | Low | Data integrity |
| DB-GOV-002 | Tenant table without row-level security | Low | Tenant isolation |
| DB-GOV-003 | Tables without change timestamps | Info | Change traceability |

### REST API

| ID | Check | Severity | Reference |
|---|---|---|---|
| API-TRN-001 | API reached over plain HTTP | High | OWASP API8:2023 Security Misconfiguration |
| API-HDR-001 | HTTPS responses without HSTS | Low | OWASP API8:2023 Security Misconfiguration |
| API-HDR-002 | Responses without X-Content-Type-Options | Low | OWASP API8:2023 Security Misconfiguration |
| API-HDR-003 | Server version disclosed in headers | Low | OWASP API8:2023 Security Misconfiguration |
| API-HDR-004 | HTML responses without Content-Security-Policy | Low | OWASP API8:2023; OWASP Secure Headers Project |
| API-HDR-005 | HTML responses can be framed by other sites | Low | OWASP API8:2023; OWASP Secure Headers Project |
| API-HDR-006 | HTML responses without Referrer-Policy | Info | OWASP API8:2023; OWASP Secure Headers Project |
| API-TLS-001 | Server accepts TLS 1.0 or 1.1 | Medium | OWASP API8:2023; CWE-326 |
| API-TLS-002 | Certificate not trusted, expired or for another host | High | OWASP API8:2023; CWE-295 |
| API-TLS-003 | Certificate expires within 30 days | Low | OWASP API8:2023; CWE-295 |
| API-CRS-001 | CORS allows any origin with credentials | High | OWASP API8:2023 Security Misconfiguration |
| API-CRS-002 | CORS reflects any origin | Low | OWASP API8:2023 Security Misconfiguration |
| API-CKE-001 | Cookie without security attributes | Medium | OWASP API8:2023 Security Misconfiguration |
| API-AUT-001 | Endpoint works without authentication | High | OWASP API2:2023 Broken Authentication |
| API-AUT-002 | Write request saved without authentication | Medium | OWASP API2:2023 Broken Authentication |
| API-ERR-001 | Error response reveals internal details | Medium | OWASP API8:2023 Security Misconfiguration |
| API-EXP-001 | Response exposes a sensitive field | Medium | OWASP API3:2023 Broken Object Property Level Authorization |
| API-GOV-001 | Routes in the code have no saved request | Info | OWASP API9:2023 Improper Inventory Management |
| API-GOV-002 | Secret written directly in a saved request | Low | Secret management |

The HTML header checks look only at responses with `Content-Type: text/html`; an origin that
answers only JSON gets none of them. The TLS checks make two connections per `https://` origin
(a raw TLS 1.0 ClientHello, then one `HEAD /` that reads the certificate). They count toward the
limit of 200 requests per run and are not made against Production without consent. Cipher
strength is not checked.

### Source code

| ID | Check | Severity | Reference |
|---|---|---|---|
| CODE-SEC-001 | Secret written in the source code | High | OWASP A07:2021 Identification and Authentication Failures; CWE-798 |
| CODE-SEC-002 | Secret file committed to the repository | High | CWE-540 |
| CODE-SEC-003 | Secret in the git history | High | CWE-798; CWE-540 |
| CODE-SEC-004 | High-entropy string that looks like a secret | Medium | CWE-798 |
| CODE-INJ-001 | SQL built from values | Medium | OWASP A03:2021 Injection; CWE-89 |
| CODE-INJ-002 | Shell command built from values | Medium | OWASP A03:2021 Injection; CWE-78 |
| CODE-INJ-003 | Unsafe deserialization | Medium | OWASP A08:2021 Software and Data Integrity Failures; CWE-502 |
| CODE-CRY-001 | Weak hash used for passwords | Medium | OWASP A02:2021 Cryptographic Failures; CWE-916 |
| CODE-CFG-001 | TLS certificate verification turned off | Medium | OWASP A02:2021 Cryptographic Failures; CWE-295 |
| CODE-CFG-002 | Debug mode enabled | Low | OWASP A05:2021 Security Misconfiguration |
| CODE-CFG-003 | CORS allows any origin | Medium (Low when credentials are not allowed) | OWASP A05:2021 Security Misconfiguration; CWE-942 |
| CODE-AUT-001 | Token signature or expiry not verified | High | OWASP API2:2023 Broken Authentication; CWE-347 |
| CODE-IAC-001 | Container runs as root | Medium | CIS Docker Benchmark 4.1 |
| CODE-IAC-002 | Remote script piped to a shell | Medium | CIS Docker Benchmark 4.9; OWASP A08:2021 |
| CODE-IAC-003 | Base image not pinned | Low | CIS Docker Benchmark 4.2 |
| CODE-IAC-004 | Container with host-level privileges | High | CIS Docker Benchmark 5.4, 5.9, 5.15 |
| CODE-IAC-005 | Docker socket mounted into a container | High | CIS Docker Benchmark 5.31 |
| CODE-IAC-006 | Database port published on all interfaces | Low | CIS Docker Benchmark 5.13 |
| CODE-DEP-001 | Dependency with a known vulnerability | Highest severity of its vulnerabilities | OWASP A06:2021; CWE-1395 |
| CODE-GOV-001 | Dependency manifest without a lockfile | Info | OWASP A06:2021 Vulnerable and Outdated Components |

CODE-SEC-001 knows these token shapes: AWS access keys, private key blocks, GitHub (classic,
fine-grained, app), GitLab, Slack, Stripe (live and restricted), Google API, OpenAI, Anthropic,
npm, SendGrid, Twilio, Azure Storage account keys and JWTs. CODE-SEC-004 reports a quoted
string of 32 or more base64 characters with high entropy that is not a hex digest or UUID; it
skips lockfiles, `*.min.js`, `*.map`, `*.svg`, test folders and lines with `integrity`,
`sha256-`, `sha512-` or `data:image/`.

CODE-SEC-003 reads `git log -p` of all branches (the last 5,000 commits, at most 256 MB) and
reports a secret once per file and name, at the newest commit that added it, when it is no longer
in the current files. Lockfiles, vendored and build folders and binary files are skipped. Turn it
off with "Scan git history" in the setup.

The Docker checks read every `Dockerfile`, `*.Dockerfile`, `Dockerfile.*` and compose file
(`docker-compose*.yml`, `compose*.yaml`) of the repository.

### Dependencies (OSV)

CODE-DEP-001 reads the lockfiles of each repository (`Cargo.lock`, `package-lock.json`,
`yarn.lock`, `pnpm-lock.yaml`, `requirements*.txt` with pinned versions, `poetry.lock`,
`Pipfile.lock`, `go.sum`, `composer.lock`, `Gemfile.lock`) and looks the packages up in the
[OSV](https://osv.dev) database. The lookup is off until you choose a source:

- **Online** ("Check dependencies online (OSV.dev)" in the setup, `--osv` on the command line):
  sends package names, versions and ecosystems to `api.osv.dev`, nothing else. Answers are cached
  for 7 days in `<data dir>/security_audit/osv_cache/`. When OSV.dev cannot be reached, cached
  answers of any age are used and the rest is listed under "Not checked"; the run is then
  incomplete. The request can be turned off in Preferences > Privacy ("Dependency vulnerability
  lookup").
- **Offline** (`--osv-db <path>`): a folder of OSV JSON files or an ecosystem `all.zip`, for
  example `https://osv-vulnerabilities.storage.googleapis.com/npm/all.zip` (`crates.io`, `PyPI`,
  `Go`, `Packagist`, `RubyGems` work the same way). Nothing is sent.

The severity is the highest severity of the package's vulnerabilities (GitHub advisory severity,
otherwise Medium). The evidence lists up to five advisory ids with their fixed versions.

Files over 1 MB, files that are not UTF-8 text and lines longer than 2,000 bytes (minified code)
are not read; their number is listed under "Not checked". A source code match in a test folder is
reported as Info. Each check lists at most 50 matches;
the rest are counted under "Not checked". Secret values are never stored: the evidence shows the
variable name and `«redacted»`.

## What is never done

Without the Active API scope (see below):

- No write to a database, no statement other than catalog reads, no table data read.
- No `POST`, `PUT`, `PATCH` or `DELETE` request; no request to a Production API without consent
  (see below).
- No response body is kept: only status codes, response headers with credentials and cookies redacted, and the names of JSON keys.
- No AI agent runs in your repository folder. The AI only sees a private copy (see below).
- No secret, row value or response body reaches the AI, the saved run or the report.
- No network request for dependencies unless you turn on the online OSV lookup; then only
  package names, versions and ecosystems are sent.
- The git history is read with `git log` in your folder; nothing is checked out or changed.

## Active API tests

A fourth scope, **Active API**, sends crafted requests to find what the passive checks cannot
see. It is off by default and is described in ADR 0053. Turn it on in Project > Security Audit
(or Project > Active API Tests…): tick **Active API**, choose one environment (not "All"), allow
it by typing the environment's name, and fill in account B.

- **Allowed per environment.** In Project > Security Audit you allow active tests for one
  environment by typing its name. The permission records who gave it and when, and ends when the
  environment's kind changes, when it is renamed or removed, or after 90 days.
- **Never on Production**, and never on an environment whose kind is not set and cannot be told
  from its name. No flag or dialog overrides this.
- **Two accounts.** Account A uses the environment's `login_user`/`login_password`; account B
  uses `login_user_b`/`login_password_b` (the password is kept in the system keychain).
- **What is sent:**
  - Object access (BOLA): saved `GET` requests with a variable in the path that answer account A
    are sent again as account B (at most 50).
  - Mass assignment: an integration test step you choose (`POST`/`PUT`/`PATCH` with a JSON object
    body) is run with extra fields such as `role: "admin"`, inside its suite so the suite's
    cleanup runs.
  - Rate limits: 30 sign-in attempts in at most 3 seconds with an account that does not exist
    (`tabular-ratelimit-<run>@invalid.example`), and 30 reads of one `GET` endpoint.
  - Injection: detection payloads only (quotes, `{{7*7}}`, a harmless marker tag) in the query
    parameters of saved `GET` requests, one parameter at a time, after a baseline request.
- **Limits:** at most 300 requests per run and 10 per second (except the rate-limit bursts);
  the stage stops after 5 server errors or failed requests in a row.
- **What is stored:** status codes, header names, JSON key names, counts and the labels of the
  payloads Tabular sent. Response bodies and the other account's data are never stored, logged,
  sent to the AI or written to a report.
- **Tell your team first:** injection payloads can raise WAF or intrusion-detection alarms.

| Check | Finding | Severity |
|---|---|---|
| API-ACT-001 | Account B gets the same object as account A (BOLA) | High |
| API-ACT-002 | 30 failed sign-ins get no 429, no `Retry-After` and no rate-limit headers | Medium |
| API-ACT-003 | 30 reads of one endpoint get no 429 and no rate-limit headers | Low |
| API-ACT-004 | A payload causes a database error, a stack trace, an evaluated template, a new server error or a reflected marker in HTML | High (database error, stack trace, template), Medium (others) |
| API-ACT-005 | A privileged field sent on write comes back in the response or a later read | High |

When a probe cannot run (no second account, sign-in fails, no suitable request, budget used up,
server unstable) the reason is listed under "Not checked". If the mass-assignment suite's cleanup
fails, the run is marked incomplete with "test data may be left behind".

The CLI runs the scope only with `--active` and a permission given in the app; it refuses
Production and an environment without a valid permission. The MCP tool never runs it: asking
`run_security_audit` for the `active` scope is an error.

## How the AI is used

AI review is optional (the **AI review** checkbox, saved per project). It uses the assistant
chosen in Settings > AI Assistant. With an API provider it also needs AI network access in Privacy
settings. The AI gets two separate turns.

**Turn 1: databases and REST API.** The AI receives the rule findings (check, title, target,
evidence) and the collected facts: connection names and settings, user names and their
privileges, table and column names, request methods and paths, status codes, header names and
JSON key names (header values with credentials redacted). It does not receive passwords, tokens, cookies, row values or response bodies. It
returns a review per finding (confirmed, likely false positive, needs review, with a note and a
fix) and up to 15 suggestions. Suggestions must name a target that exists in the facts; others are
dropped.

**Turn 2: source code.** With a CLI agent (Claude Code, Gemini CLI, ...) Tabular makes a private
copy of the last commit of each repository in its own cache folder (never your working folder) and
starts the agent there with read-only tools (Claude Code: Read, Grep, Glob, LS) and without the
Tabular MCP server. With an API provider the AI receives short, redacted excerpts of the files that
the findings and the API routes point at; files that hold secrets (`.env`, keys, credential
files) and files that are not committed are never quoted. This turn does not receive any database or API fact. It
returns a review per code finding and up to 20 suggestions; each suggestion must name a file and
line that exist in the repository, and text is cleaned before it is stored.

A turn that fails (timeout, no backend, unreadable answer) is reported as "AI review did not
complete" and the rule findings stay as they are.

**Verdicts.** "At risk" when an open rule finding is High or Critical, "Attention" for lower
open findings, "Clean" when none is open, and "Incomplete" when none is open but part of the audit
could not run (a connection could not be reached, the database facts could not be read, or the run
was cancelled). A declined Production probe is your choice and does not make a run incomplete.

**Why the AI cannot change the verdict.** The verdict is computed from the open rule findings
only. AI suggestions are shown in their own section and an AI review can propose a different
severity, but the finding keeps the rule's severity. An answer that is wrong or manipulated by text
inside the audited systems can therefore add noise, but cannot hide a finding or turn "At risk"
into "Clean".

**Only changed code.** With *Only code changed since the last review* on (the default), each
repository's AI turn reads only the files changed between the commit the AI last reviewed in full
and the current `HEAD` (`git diff --name-only <commit>..HEAD`). The AI's earlier notes on findings
in unchanged files, and its earlier suggestions in files that still exist and did not change, are
carried into the new run. When nothing changed and no new rule finding appeared, the AI is not
called at all. The rule checks still scan every file: they run locally and cost nothing. A
repository falls back to a full read when there is no earlier complete review, the earlier commit
is gone (for example after a rebase), or the folder is not a git repository. Each run records the
basis per repository (`code_basis`), shown under the result and in the report.

**Progress.** While the audit runs the window shows a progress bar and the list of steps (database
configuration, a scan per repository, REST API, AI review, an AI read per repository), each marked
waiting, running, done or skipped.

## Production consent

When the chosen environment is Production and REST API is ticked, Tabular asks
"Probe a Production API?" before sending anything. If you decline, the API checks that need no
request (for example a write request saved without authentication) still run, and the report lists
"probing a Production API needs --allow-production" under "Not checked". The CLI needs
`--allow-production`. The MCP tool never probes a Production API: an agent cannot give this
consent on the user's behalf, so a call with `allow_production: true` on a Production environment is
refused, and without it the static API checks run.

## Accepting findings

A rule finding can be accepted with a written reason of at least 10 characters (**Accept...** in
the list). Accepted findings no longer count towards the verdict or the CLI exit code, stay visible
in the "Accepted" section and in the report's "Accepted risks", and can be reopened. Acceptance is
stored per project and matched by a fingerprint of the check and its target, so it survives later
runs.

## Comparing runs

Every run is saved. The window and the report show how many findings are new and how many were
fixed since the previous run; the report lists the fixed ones in "Fixed since the previous audit".
A finding counts as fixed only when its area was checked again: a connection that could not be
reached, a scope that did not run, a declined Production probe or a cancelled run never turns the
previous findings into "fixed".

## Scheduled audits

The **Schedule** row in the audit setup (or Project > Audit Schedule…) runs the audit of the
project once a day: set **Run daily at** (`HH:MM`, local time), tick **Enabled**, and choose an
environment, or keep **Same as Audit setup** to use the environment saved with the setup.

- Scheduled runs use the rules only: no AI review, no Active API tests, and no probes of a
  Production API (those need a person's consent). The scopes follow the saved setup: databases,
  REST API and source code.
- A schedule runs while Tabular is open. When the app was closed at the scheduled time, the run
  starts once when it opens later that day; missed days are not repeated.
- A scheduled run waits when an audit of the same project is already running, and **Run** waits
  while a scheduled run is in progress.
- A notice appears only when a scheduled run finds new open High or Critical findings. A failed
  run shows an error. Every run is saved and appears in the history and the trend, marked as
  scheduled.
- The schedule is personal: it is stored with your audit settings and never shared with the team.

When Tabular is closed, run the CLI from cron instead (the project is the first argument):

```
0 6 * * * tabular audit "Shop" --env Staging --report "$HOME/audits/shop.md"
```

## Trend

The **Trend** section plots the open rule findings per severity over the last 50 runs (Critical,
High and Medium; tick **Show Low and Info** for the rest). Accepted findings and AI suggestions are
not counted. Hover a point to see the date, the count, and how many findings were new and fixed
compared with the run before it. Hollow points are incomplete runs: some areas could not be checked,
so a drop there is not proof of a fix. Under the plot, "Last 30 days" sums the new and fixed
findings. The section needs at least two runs.

## Shared with your team

A project shared through Team Sync carries its audit results to your teammates:

- **Shared:** accepted findings with their reason and time, findings you reopened (so a teammate's
  older acceptance does not come back), and the latest run (findings, evidence without secrets,
  "Not checked", the operator who ran it).
- **Never shared:** the AI review switch, the saved setup, the schedule, and the Active API consent.

When two people accept or reopen the same finding, the newest action wins on every machine; an
acceptance and a reopen at the same moment keep the acceptance. A pulled run is added to the history
once; it never replaces or deletes a local run. Integration test suites and Data Health checks of the
project are shared the same way (see `docs/HTTP_API_REPOSITORY.md`).

## The report

**Export report...** writes the latest run as PDF, Markdown, HTML, JSON or SARIF; the format
follows the file extension. PDF, Markdown, HTML and JSON come from the same document and have the
same sections:

1. Cover: project, environment, date, run id, operator, a confidentiality line.
2. Executive summary: verdict, counts per severity and per scope, new and fixed since the previous
   audit, top risks.
3. Scope and method, including the limitations of an automated review.
4. Findings overview (one table).
5. Detailed findings: evidence, recommendation, reference and the AI review when present.
6. AI suggestions (verify before acting).
7. Accepted risks.
8. Fixed since the previous audit.
9. Not checked.
10. Appendix A (checks performed) and Appendix B (severity scale).

SARIF 2.1.0 (`.sarif`) is meant for code scanning tools such as GitHub code scanning. It holds
the rule findings only (no AI suggestions), with the stored, redacted evidence; code findings
point to the file and line, other findings name their target, and accepted findings carry a
suppression with your reason.

The PDF is written by Tabular's own PDF writer (`crates/tabular-core/src/pdf_writer.rs`, shared with API docs and the diagram export) with the standard PDF fonts (Helvetica and Courier). These fonts
cover Latin-1 only: other characters, such as CJK table names, print as `?` in the PDF. Markdown,
HTML and JSON keep every character. The HTML file is self-contained and prints cleanly from a
browser.

## Command line

```
tabular audit <project> [--env NAME] [--scope db,api,code] [--allow-production]
              [--fail-on info|low|medium|high|critical] [--report FILE]...
              [--osv | --osv-db PATH] [--active]
```

The CLI runs the rules only (AI review is available in the app). It prints one line per open
finding, the summary, and writes each `--report` file. The exit code is 1 when an open finding is
at or above `--fail-on` (default `high`), or when the audit is incomplete.

CI example:

```yaml
- name: Security audit
  run: |
    tabular audit "Shop" --env Staging --scope db,api \
      --fail-on high --report audit.pdf --report audit.md
- uses: actions/upload-artifact@v4
  if: always()
  with:
    name: security-audit
    path: audit.*
```

Upload to GitHub code scanning:

```yaml
- name: Security audit
  run: tabular audit "Shop" --scope code --osv --report audit.sarif
- uses: github/codeql-action/upload-sarif@v3
  if: always()
  with:
    sarif_file: audit.sarif
```

## MCP tool

`run_security_audit(project, env?, scopes?, allow_production?)` runs the same rules as the CLI
and returns the findings, the verdict and the "Not checked" list. Database facts are read only for
connections the calling agent may use (Settings > Agent Access); a blocked connection stays hidden
and is only counted in "Not checked". The tool never returns secrets, row values or response
bodies. Review the findings with the user before acting on them.

## Storage

| What | Where |
|---|---|
| Settings per project (AI review on/off, accepted and reopened findings, the last setup: environment, scopes, only changed code, online OSV lookup, git history, the daily schedule) | `<data dir>/security_audit/<project id>.settings.json` |
| Runs (newest 50 per project) | `<data dir>/security_audit/runs/<project id>/<run id>.json` |
| Private repository copies for the AI | the AI agent workspace cache (`repos` folder) |
| OSV answers (online lookup, 7 days) | `<data dir>/security_audit/osv_cache/<ecosystem>/<name>@<version>.json` |

## Not yet covered

- Vertical privilege checks (a normal user calling admin endpoints); Active API covers object
  access between two users of the same role.
- Injection probes in path segments, headers and request bodies (today: query parameters of
  `GET` requests only).
- Sampling values to confirm sensitive data (today only column and field names are used).
- AI review from the CLI and the MCP tool.
- CVSS vector scoring for dependencies (today: advisory severity or Medium).
- Kubernetes manifests, Terraform and Helm.
- TLS cipher-suite enumeration.
- Repositories known only by URL.
