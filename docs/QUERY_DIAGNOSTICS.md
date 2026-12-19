# Error checking in the query editor

Tabular checks your query while you type and underlines mistakes before you run it.
Errors get a red wavy underline, warnings a yellow one. A dot (error) or triangle
(warning) appears next to the line number, and a counter in the bottom-left corner of the
editor shows how many problems the query has.

Hover an underline to open a card that explains the problem: what is wrong, why it matters,
a short wrong/right example, and buttons to apply the suggested fix. See
[Reading a problem](#reading-a-problem).

Besides mistakes, the editor also points out risky or slow patterns, such as a `DELETE`
without `WHERE` or a join on a column that has no index. These suggestions use a blue
(information) or yellow (warning) underline and can be turned off.

## What is checked

| Check | Example | Databases |
|---|---|---|
| Unterminated string, quoted name or block comment | `WHERE name = 'abc` | all SQL |
| Unbalanced parentheses | `COUNT(id FROM t` | all SQL |
| Stray or duplicate commas | `SELECT a, b, FROM t` | all SQL |
| Misspelled statement or clause keyword | `SELEC`, `FORM users`, `ODER BY` | all SQL |
| Syntax errors from the SQL parser for your dialect | `SELECT a FROM t WHERE` | PostgreSQL, MySQL, SQLite, SQL Server |
| Table or view does not exist | `FROM custmers` | all SQL |
| Column does not exist (qualified or not) | `o.totl`, `SELECT nmae FROM users` | all SQL |
| Unknown table alias | `x.id` with no `x` in FROM | all SQL |
| Table name used although it has an alias | `users.id` in `FROM users u` | all SQL |
| Ambiguous column | `id` when two joined tables have `id` | all SQL |
| Wrong letter case for a name created with quotes | `username` for `"userName"` | PostgreSQL |
| INSERT value count does not match the columns | `INSERT INTO t (a, b) VALUES (1)` | all SQL |
| Column listed twice in INSERT | `INSERT INTO t (id, id)` | all SQL |
| UNION/INTERSECT/EXCEPT branches return different column counts | | all SQL |
| Errors found by the server (types, functions, GROUP BY, permissions, …) | see below | PostgreSQL, MySQL, SQLite, SQL Server |
| Error from the last run, marked where it happened | | all |
| Invalid JSON (line and column), unknown query field, unknown `$operator`, unknown collection | `{"$mtch": …}` | MongoDB |
| Unknown command, command the editor does not run, wrong number of arguments | `GTE key`, `GET a b` | Redis |

### Style and performance suggestions

These are not errors: the query runs, but it may do more than you meant or run slowly.

| Suggestion | Example | Code |
|---|---|---|
| `SELECT *` in the outer select list | `SELECT * FROM users` | SQL4001 |
| `DELETE` without `WHERE` | `DELETE FROM users` | SQL4002 |
| `UPDATE` without `WHERE` | `UPDATE users SET active = false` | SQL4003 |
| `DROP` without `IF EXISTS` | `DROP TABLE staging` | SQL4004 |
| Join column has no index | `JOIN orders o ON o.user_id = u.id` | SQL4005 |
| Filter or `GROUP BY` column has no index | `WHERE email = ?` | SQL4006 |
| Index cannot be used (function on the column, leading wildcard) | `WHERE LOWER(email) = ?` | SQL4007 |
| `JOIN` without `ON` or `USING` | `FROM users u JOIN orders o WHERE …` | SQL4008 |

Index suggestions appear only after the connection's index list has been loaded, so they
never guess. They offer a `CREATE INDEX` statement to copy instead of running it.

Table and column checks use the schema Tabular already cached for the connection (the same
data autocomplete uses). If a table's columns are not cached yet, Tabular loads them in the
background and checks again. Nothing is marked while the schema is unknown, so a fresh
connection shows syntax problems first and schema problems a moment later.

Objects created earlier in the same script are understood: after
`CREATE TEMP TABLE scratch (...)` or `ALTER TABLE users ADD COLUMN nickname text`, later
statements that use them are not marked. CTEs, subqueries (including correlated ones),
derived tables, table functions such as `generate_series()`, temporary tables (`#tmp`) and
tables in other schemas or databases are not checked column by column.

## Confirming with the server

When the connection is open, Tabular also asks the server to prepare each changed
statement **without running it**:

- **PostgreSQL**: the statement is parsed and analysed inside a `READ ONLY` transaction
  with a short lock timeout, then rolled back.
- **MySQL**: the statement is prepared (`COM_STMT_PREPARE`) in the tab's database.
- **SQLite**: the statement is prepared and never stepped.
- **SQL Server**: the statement is compiled with `SET NOEXEC ON`. SQL Server does not
  report missing tables at compile time, so for SQL Server Tabular's own table check stays
  active.

The server's message replaces the local one and is shown at the token it points to. If the
server accepts a statement, local warnings for it are dropped, so dialect features that
Tabular's parser does not know are never marked. While the server is checking, uncertain
local marks wait for its answer instead of flickering.

Only idle pool connections are used. If all connections are busy with your queries,
the check waits and tries again later; it never delays a query you run.

Statements are not sent to the server when the text uses `{{KEY}}` or `${var}`
placeholders, when an earlier statement in the script creates or alters objects, or when
the statement is larger than 64 KB.

## Reading a problem

Rest the pointer on an underline for a moment and a card opens below the line. Use
**Edit > Show Hover Info** (Cmd+Shift+Space / Ctrl+Shift+Space) to open the card for the
problem at the cursor without the mouse. The card stays open while the pointer is over the
underline or the card; press Esc or click elsewhere to close it.

The card shows, from top to bottom:

- **Title and code**, for example *Column does not exist* `SQL2002`, and where the problem
  was found. Server errors also show the server's own code, such as `SQLSTATE 42703` or
  `MySQL error 1054 (42S22)`.
- **The message** for this query, and a hint when there is one.
- **Why**: a plain explanation of the problem and how to fix it.
- **Example**: a short wrong and right version.
- **Related locations**: for example the tables in scope for an unknown column. Click one to
  move the cursor there.
- **Fix buttons** (up to three), and *Copy CREATE INDEX* for index suggestions.
- **Learn more** opens the matching entry in [Problem codes](#problem-codes).
  **Copy message** copies the code and message. **Hide this rule** (suggestions only) stops
  showing that rule.

Hovering the mark next to the line number shows the same information in short form.

## Quick fixes

Many problems come with a suggestion, for example the closest column name. Apply it with
**Edit > Quick Fix** (Cmd+. / Ctrl+.), from the editor's right-click menu, or with the
buttons in the Problems list.

## Problems list and navigation

- Click the counter in the bottom-left corner of the editor, or use
  **Edit > Show Problems**, to open the Problems popup at the error. It opens right below
  (or above) the line with the error and lists only the problems on that line, with their
  code, line and column. If the cursor is not on a line with a problem, it first moves to
  the next one. The arrow buttons in the popup step to the previous or next problem, and the
  popup follows. It closes when the cursor leaves the line.
- **Edit > Next Problem** (F8) and **Edit > Previous Problem** (Shift+F8) move between
  problems.
- **Go to error** in the result area uses the same location as the error mark.

## Settings

**Preferences > Editor > Error checking**

- **Check queries while typing**: turns all marks on or off. Also available as
  **Edit > Toggle Error Checking While Typing**.
- **Confirm with the server**: *Except Production connections* (default), *All
  connections*, or *Never*. Connections are Production when their environment label says
  so.
- **Suggest style and performance improvements**: turns the
  [style and performance suggestions](#style-and-performance-suggestions) on or off. Also
  available as **Edit > Toggle Style and Performance Suggestions**. While it is on, the same
  suggestions are not repeated as a message after you run the query.
- **Hidden rules**: rules you hid with *Hide this rule*. Click **Show again** to bring a rule
  back.

Texts larger than 512 KB are not checked.

## Problem codes

Every problem has a stable code, shown on its card and in the Problems list. Codes are
never renumbered; new ones are added at the end of their group.

### Syntax codes

### SQL1001

**Unterminated string literal**

A string starts with a quote but never ends. Everything after the opening quote is read as text, so the rest of the statement is lost. Add the closing quote; to write a quote inside a string, double it.

```sql
-- Wrong
WHERE name = 'O'Brien'
-- Right
WHERE name = 'O''Brien'
```

### SQL1002

**Unterminated quoted name**

A quoted table or column name is opened with " or [ but never closed. The database cannot tell where the name ends. Add the matching closing quote or bracket.

```sql
-- Wrong
SELECT "user name FROM users
-- Right
SELECT "user name" FROM users
```

### SQL1003

**Unterminated block comment**

A /* comment has no matching */, so everything that follows is treated as a comment and nothing runs. Close the comment, or use -- for a one-line comment.

```sql
-- Wrong
/* todo SELECT 1
-- Right
/* todo */ SELECT 1
```

### SQL1004

**Unbalanced parentheses**

Every opening parenthesis needs a closing one and vice versa. Count the parentheses around function calls, IN lists and subqueries.

```sql
-- Wrong
SELECT COUNT(id FROM t
-- Right
SELECT COUNT(id) FROM t
```

### SQL1005

**Misplaced comma**

A comma separates items in a list, so it cannot appear before a keyword, before a closing parenthesis or twice in a row. Remove the extra comma or add the missing item.

```sql
-- Wrong
SELECT a, b, FROM t
-- Right
SELECT a, b FROM t
```

### SQL1006

**Unknown statement**

A statement must begin with a keyword such as SELECT, INSERT, UPDATE or CREATE. This word is not one the database knows, usually because of a typo.

```sql
-- Wrong
SELEC id FROM users
-- Right
SELECT id FROM users
```

### SQL1007

**Misspelled keyword**

This word is not a table or column Tabular knows and is one letter away from a clause keyword, so the database will most likely report a syntax error. Replace it with the keyword it resembles.

```sql
-- Wrong
SELECT id FORM users
-- Right
SELECT id FROM users
```

### SQL1008

**Syntax error**

Tabular's local SQL parser could not read the statement at this point. The message says what it expected. Dialect features the parser does not know can trigger this; the server check removes the mark when the server accepts the statement.

```sql
-- Wrong
SELECT a FROM t WHERE
-- Right
SELECT a FROM t WHERE a > 0
```

### Schema codes

### SQL2001

**Table or view does not exist**

No table or view with this name is in the cached schema of the current database. Check the spelling, or refresh the connection if the table was created recently.

```sql
-- Wrong
SELECT * FROM custmers
-- Right
SELECT * FROM customers
```

### SQL2002

**Column does not exist**

None of the tables in the FROM clause has a column with this name. The closest existing name is offered as a fix. If the column was added recently, refresh the connection.

```sql
-- Wrong
SELECT nmae FROM users
-- Right
SELECT name FROM users
```

### SQL2003

**Unknown table or alias**

The part before the dot must be a table or alias listed in the FROM clause of this query. Add the table to FROM, or use one of the names already in scope.

```sql
-- Wrong
SELECT x.id FROM users u
-- Right
SELECT u.id FROM users u
```

### SQL2004

**Table has an alias in this query**

Once a table gets an alias, the original name is no longer valid as a qualifier in that query. Use the alias instead.

```sql
-- Wrong
SELECT users.id FROM users u
-- Right
SELECT u.id FROM users u
```

### SQL2005

**Ambiguous column**

Two or more tables in the FROM clause have a column with this name, so the database cannot decide which one you mean. Qualify it with the table name or alias.

```sql
-- Wrong
SELECT id FROM users u JOIN orders o ON o.user_id = u.id
-- Right
SELECT u.id FROM users u JOIN orders o ON o.user_id = u.id
```

### SQL2006

**Wrong letter case for a quoted name**

PostgreSQL folds unquoted names to lower case, so a table or column created with double quotes and capital letters can only be reached by quoting it with the exact same case.

```sql
-- Wrong
SELECT username FROM accounts
-- Right
SELECT "userName" FROM "Accounts"
```

### SQL2007

**Column and value counts differ**

INSERT assigns values to columns by position, so the number of values must equal the number of columns listed (or all columns of the table when no list is given).

```sql
-- Wrong
INSERT INTO t (a, b) VALUES (1)
-- Right
INSERT INTO t (a, b) VALUES (1, 2)
```

### SQL2008

**Column listed twice**

A column can only be assigned once in an INSERT column list. Remove the duplicate.

```sql
-- Wrong
INSERT INTO t (id, id) VALUES (1, 2)
-- Right
INSERT INTO t (id, name) VALUES (1, 'x')
```

### SQL2009

**UNION branches have different column counts**

UNION, INTERSECT and EXCEPT combine rows position by position, so every branch must return the same number of columns. Add or remove columns so the branches match.

```sql
-- Wrong
SELECT a, b FROM t UNION SELECT a FROM u
-- Right
SELECT a, b FROM t UNION SELECT a, NULL FROM u
```

### SQL2010

**String used as a name**

Single quotes make a string value, not a table or column name. Use double quotes (or backticks in MySQL, brackets in SQL Server) to quote a name.

```sql
-- Wrong
SELECT 'name' FROM users
-- Right
SELECT "name" FROM users
```

### SQL2011

**Unknown variable in the active environment**

The query uses `{{name}}`, but the active project environment has no variable with that name (secret variables are never available to SQL). The query is not run until the variable exists or the text is changed.

```sql
-- Wrong
SELECT * FROM {{tabel}}
-- Right
SELECT * FROM {{table}}
```

### Server codes

### SQL3001

**Rejected by the server**

The server prepared this statement without running it and reported an error. The message is the server's own; it knows about types, functions, permissions and GROUP BY rules that Tabular does not check locally.

### SQL3002

**Error from the last run**

The last time this query ran, the server failed at this position. The mark disappears when the text here changes or the query runs successfully.

### Suggestion codes

### SQL4001

**SELECT * returns every column**

Selecting every column moves more data than needed, prevents index-only scans and breaks code that depends on column order when the table changes. List the columns you need.

```sql
-- Wrong
SELECT * FROM orders
-- Right
SELECT id, total, created_at FROM orders
```

### SQL4002

**DELETE without WHERE removes every row**

Without a WHERE clause this statement deletes the whole table. If that is intended, consider TRUNCATE or run it inside a transaction so it can be rolled back.

```sql
-- Wrong
DELETE FROM sessions
-- Right
DELETE FROM sessions WHERE expires_at < NOW()
```

### SQL4003

**UPDATE without WHERE changes every row**

Without a WHERE clause every row of the table is updated. Add a condition that selects only the rows you mean, or run inside a transaction so you can check the row count first.

```sql
-- Wrong
UPDATE users SET active = 0
-- Right
UPDATE users SET active = 0 WHERE last_login < '2024-01-01'
```

### SQL4004

**DROP without IF EXISTS**

DROP fails with an error when the object is already gone, which stops scripts that are meant to be re-runnable. IF EXISTS makes the statement succeed either way.

```sql
-- Wrong
DROP TABLE tmp_import
-- Right
DROP TABLE IF EXISTS tmp_import
```

### SQL4005

**Join column has no index**

The column used in this join condition is not indexed, so the database has to scan the whole table for every join. An index on the join column lets it look rows up directly.

```sql
-- Wrong
JOIN orders o ON o.user_id = u.id   -- no index on orders.user_id
-- Right
CREATE INDEX idx_orders_user_id ON orders (user_id);
```

### SQL4006

**Filter or GROUP BY column has no index**

The column used to filter or group rows is not indexed, so the database reads every row to find matches. On large tables an index on these columns makes the query much faster.

```sql
-- Wrong
WHERE email = 'a@b.c'   -- no index on email
-- Right
CREATE INDEX idx_users_email ON users (email);
```

### SQL4007

**Index cannot be used here**

The column is indexed, but wrapping it in a function, casting it or using a leading wildcard in LIKE hides the value from the index, so the database scans the table anyway. Rewrite the condition so the bare column is compared.

```sql
-- Wrong
WHERE LOWER(email) = 'a@b.c'
-- Right
WHERE email = 'a@b.c'   -- or create an index on LOWER(email)
```

### SQL4008

**JOIN without a condition**

A JOIN with no ON or USING clause combines every row of one table with every row of the other (a cross product). Add the join condition, or write CROSS JOIN if that is intended.

```sql
-- Wrong
FROM users u JOIN orders o
-- Right
FROM users u JOIN orders o ON o.user_id = u.id
```

### MongoDB codes

### MDB5001

**Invalid JSON**

The query must be a JSON document. The message points at the first character the parser could not read; common causes are a missing comma, a trailing comma or unquoted keys.

```json
// Wrong
{"collection": "users" "filter": {}}
// Right
{"collection": "users", "filter": {}}
```

### MDB5002

**Unknown query field**

A MongoDB command is JSON: collection plus filter, projection, sort, skip and limit (find) or pipeline (aggregate), or an op such as count, distinct, insertOne, updateMany or deleteOne. The runner refuses an unknown field or a value of the wrong shape, such as an update without $ operators.

```json
// Wrong
{"collection": "users", "where": {}}
// Right
{"collection": "users", "filter": {}}
```

### MDB5003

**Unknown operator**

Keys that start with $ are MongoDB operators, and this one does not exist. MongoDB rejects unknown operators. Check the spelling against the suggested operator.

```json
// Wrong
{"age": {"$gtee": 18}}
// Right
{"age": {"$gte": 18}}
```

### MDB5004

**Collection does not exist**

No collection with this name is in the cached list for the current database. MongoDB would return no documents rather than an error, so the typo would go unnoticed. Check the spelling or refresh the connection.

### Redis codes

### RDS6001

**Unknown Redis command**

Redis does not have a command with this name. Commands are not case sensitive, but every letter must match. The closest known command is suggested.

```text
Wrong:
GTE user:1
Right:
GET user:1
```

### RDS6002

**Command not run by the editor**

This is a real Redis command, but the query editor does not run it because it would hold the connection open forever. Subscriptions (SUBSCRIBE, PSUBSCRIBE, SSUBSCRIBE, MONITOR) belong in Database > Redis Pub/Sub Monitor. Blocking commands such as BLPOP, BRPOP or XREAD BLOCK need a timeout greater than 0.

```text
Wrong:
BLPOP jobs 0
Right:
BLPOP jobs 5
```

### RDS6003

**Wrong number of arguments**

Each Redis command takes a fixed shape of arguments. The hint shows the expected usage; compare it with what you typed.

```text
Wrong:
GET a b
Right:
GET a
```

### RDS6004

**Unclosed quote**

Redis arguments follow redis-cli quoting: a value with spaces goes in double or single quotes. This line opens a quote and never closes it, so the editor cannot tell where the argument ends. Inside double quotes write \" for a quote; inside single quotes write '' for an apostrophe.

```text
Wrong:
SET greeting "hello world
Right:
SET greeting "hello world"
```
