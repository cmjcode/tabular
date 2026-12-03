# Harness History

Harness History turns the queries you run most often into documented query files. Each file
holds the queries for one group of related tables. Every query in it gets a label, a purpose, a
use case and notes. The AI can also suggest new queries based on a table, the active project or
the code in your Git repository.

Open it from **View > Harness History…**, from the sparkle button in the Query History panel, or
from the command palette (`History: Harness History`). For suggestions only, use **View >
Recommend Queries…** or right-click a table in the sidebar and choose **Recommend Queries…**.

## Frequent Queries

1. Pick a connection (or all), a period and a minimum number of runs, then press **Analyze**.
2. Tabular reads two local sources:
   - `query_stats`: every query run from the editor during the last 30 days, with duration
     and failures. This gives the run counts.
   - `query_history`: the distinct query texts, including older ones. A query found only here
     counts as one run.
   Queries that agents ran over MCP are left out.
3. Queries are grouped into **one file per group of related tables**:
   - The main table of a query is the table it writes to, or else the first table in `FROM`.
   - A query that joins tables puts those tables in the same group. A file can therefore hold
     several tables, for example `orders.sql` with `orders`, `customers` and `order_items`.
   - A group holds at most 6 tables. A join that would make a group larger does not merge
     groups; the query goes to the file of its main table.
   - The file is named after the table used most as a main table.
   - DDL, session commands, very long scripts and queries already documented in a Harness
     History file are skipped. The window shows how many were skipped and why.
4. Tick the groups you want, then choose one of the two buttons:
   - **Generate with AI** sends each group to the AI backend that is active in the AI
     Assistant (API or CLI agent), one request per group. String literals are masked as `'?'`
     and passwords are removed before sending. The AI only returns the label, purpose, use case
     and notes for each query id; the SQL in the file is always your own query text.
   - **Create without AI** writes the files with automatic labels such as `Select from orders +
     customers`.
5. Review the preview, untick what you do not want, and press **Save**.

## Recommendations

Choose where the ideas should come from:

| Source | What the AI receives |
|---|---|
| Table | Columns, primary and foreign keys, indexes, and your similar past queries for the tables |
| Project | The project's team memory and its saved query files, plus the tables |
| Git | Where the code in the linked repository reads or writes the tables, with the latest commits on those files |

Leave **Tables** empty to use the most frequently queried tables from the last analysis.

The SQL the AI suggests is checked before it is shown:
- It must parse.
- It must only use tables that exist in Tabular's schema cache.
- It must not repeat a query already saved.

The window lists dropped suggestions with the reason. Statements that change data are kept but
marked with a warning line. Nothing is ever run automatically.

Git recommendations need a repository linked to the diagram group of the tables (see
`docs/REPO_SETUP.md`).

## Where files go

```
<Queries>/<project query folder>/Harness History/<connection>/[<database>/]<table>.sql
```

Without an active project the files go to `<Queries>/Harness History/`. **Open Folder** shows the
location.

Saving never overwrites your work:
- New queries are appended to an existing file whose main table matches, or whose header
  already lists one of the tables.
- Existing queries keep their SQL and any documentation you wrote.
- An undocumented query gets the AI documentation once it is available.
- Run counts are refreshed on every save.

## File format

The header uses the same `-- tabular:` lines as any saved query, so opening the file connects
the tab. Each case starts with `-- ## Case N:` and carries a fingerprint that Tabular uses to
recognise the query again.

```sql
-- tabular: connection_id=4
-- tabular: connection_name=Shop
-- tabular: database=shop
-- harness: tables=orders, customers
-- harness: updated=2026-12-03 10:15
--
-- # orders, customers
-- Orders and the customers who placed them.

-- ==========================================================================
-- ## Case 1: Unpaid Orders of a Customer
-- harness: fingerprint=0a1b2c3d4e5f6071
-- harness: source=history runs=14 last=2026-11-30
-- Purpose: Lists the open orders of one customer, newest first.
-- Use case: Support checks what a customer still has to pay before a refund.
-- Notes: Change the customer id.
SELECT o.* FROM orders o JOIN customers c ON c.id = o.customer_id WHERE c.id = 42;
```

You can edit the text freely. Keep the `-- ## Case` and `-- harness: fingerprint=` lines so
later saves merge into the right case.

## For agents

The MCP tool `list_frequent_queries` returns the same grouping as JSON, read-only. Connections
blocked for the agent are left out. See `docs/MCP.md`.
