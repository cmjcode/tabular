# Merge Review Insights — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the Git sidebar's Merge Review a full reviewer workbench: before the AI says anything, Tabular itself checks the pull/merge request against the local clone (conflicts, how far behind), the project's databases (DDL and SQL in the diff, tables touched, lint against the cached schema) and the project's API knowledge (routes added/removed, saved requests, integration test suites and business flows that cover them); the AI review is run on a backend the user picks per review (Antigravity `agy`, Claude Code, Gemini CLI, Custom CLI or the HTTP API), receives those findings as context, and, for a CLI agent, can read the merge request's code at its head commit; the reviewer can then approve or request changes from Tabular.

**Architecture:** Everything that computes is headless under `src/git/review/` (`local.rs` for git facts and worktrees, `sql_in_diff.rs` for SQL/DDL extraction, `api_impact.rs` for routes, requests, suites and flows, `insights.rs` for the aggregate, its warnings and its Markdown) plus a cache-backed `SchemaSnapshot` builder in `src/agent/schema_snapshot.rs`. The GUI (`window_egui/git_jobs.rs`, new `window_egui/git_review_insights.rs`) runs `build_insights` as one background job per merge request tab right after the changed files arrive, renders the result as a card inside the merge request tab, feeds its Markdown into the existing review prompt, and manages the review worktree's lifetime. Provider calls for approve/request-changes extend `review/github.rs` and `review/gitlab.rs`.

**Tech Stack:** Rust, `eframe`/`egui`, `git` CLI through `git::cli`, `reqwest::blocking` through `git::review::http`, `sqlx` SQLite cache (`connections.db`), existing `agent::core::HeadlessSession::table_context`, `repo_endpoints::scan_file`, `query_diagnostics::lint::check_text`, `ai_assistant::start_chat_in`.

**Spec:** No separate spec. Request (user, 2026-12-10, Bahasa Indonesia): the VS Code extension at `/Users/jayuda/Documents/PROJECT/VSCODE-GITMERGE` ("GitMerge Review") is important and must live in Tabular so merge requests can be reviewed with a capable agent; the Git sidebar must become powerful through this review feature; the analysis backend must be switchable (agy, Claude, others); think like a programmer about what is needed when reviewing a merge request or working with git, and correlate with the repository, the APIs and the database so the review is thorough and prevents errors in code. Tabular already ports the extension's listing, diff, AI panel, comment, merge and close (`src/git/review/`, `docs/GIT_CLIENT.md` "Merge Review"); this plan adds what the extension does not have and what the user asked for. Decisions this plan makes for the spec it does not have:

1. **Checks are Tabular's, not the AI's.** Conflicts, DDL, lint, routes and coverage are computed deterministically and shown even when no AI is configured. The AI gets them as context and is asked to reason about them.
2. **Local clone is optional.** Without a local folder for the repository, the git section says so and everything else still runs from the diff and the project's data.
3. **The AI never gets write access.** A CLI agent reads a detached `git worktree` at the head commit, created under Tabular's data folder and removed when the review ends; Claude Code gets `Read`, `Grep`, `Glob` only; `agy` runs with its `--sandbox` extra args as configured in its profile; the API backend gets the diff only (as today).
4. **Backend choice is per review, remembered.** A combo box in the AI panel lists the enabled chat targets; the choice is stored in `GitSettings::review_target` and used until changed. The default is the AI Assistant default target, as today.
5. **No new network calls from render paths**: everything runs in `t.git.spawn` or a review thread.
6. **Approve / Request changes** post a GitHub review (`APPROVE` / `REQUEST_CHANGES`) or a GitLab approval (`/approve`) plus a note; both ask for confirmation.

## Global Constraints

- Code comments and doc comments in Bahasa Indonesia; UI strings and `docs/` in English (`tests/ui_english_strings.rs`).
- Icons only via `egui_icons::icons::ICON_*` (`tests/ui_glyph_coverage.rs`); no raw emoji in new UI strings. The existing `recommendation_badge` emoji stay as they are.
- `src/git/review/*.rs` and `src/agent/*.rs` stay headless: no `Tabular`, no `egui`. `src/agent/` must not depend on `window_egui` or `git::review`; `git::review` may depend on `agent`.
- Tokens never reach logs, prompts, error strings or the insights Markdown.
- Diff and insights sent to an API backend go through `repo_endpoints::redact_code_secrets` (diff already does; insights Markdown must too).
- Prompt budgets: diff `prompt::MAX_DIFF_CHARS` = 40,000 (unchanged); insights Markdown `MAX_INSIGHTS_CHARS` = 20,000.
- `git` calls use `git::cli::run` / `run_with_codes` / `run_text` with the module's `DEFAULT_TIMEOUT`; fetch uses the `cancel` flag of the job.
- Never report a failed settings save as success: `t.git.save_store()` errors go to `t.toasts.error`.
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` must stay clean. Format only the files you touch with `rustfmt <file>` (memory `cargo-fmt-formats-whole-crate`).
- Tests that need `git` follow `src/git/ops.rs::tests::temp_repo` (skip when `harness::resolve_binary("git")` is `None`).
- Tests that need the cache use an in-memory `SqlitePool` with the `table_cache`, `column_cache`, `foreign_key_cache` DDL copied from `src/sidebar_database.rs:1713-1719`.

## Review Focus

1. **A repository with no local folder** (`RepoEntry.path == None`, or the path no longer exists): the insights card still shows the database and API sections, the git section reads "No local clone of this repository on this computer", and the AI review runs without a worktree exactly as today. Test in Task 5 (`insights_without_local_repo_have_note_and_no_merge_facts`).
2. **An old `git` without `merge-tree --write-tree`** (git < 2.38): conflicts are "unknown", not "none"; behind/ahead still computed. Test in Task 1 (`merge_facts_unknown_conflicts_when_merge_tree_unsupported` via the parser with a non-zero code and error text).
3. **A dropped or renamed column on a table the project's endpoints read**: a warning names the table, the column and the endpoints. Test in Task 5 (`warning_for_breaking_ddl_on_table_with_endpoints`).
4. **A removed route still used by an integration test suite or business flow**: a warning names the route and the suite/flow. Test in Task 4 (`removed_route_used_by_suite_is_reported`).
5. **The review is cancelled or the tab is closed while a CLI agent is reading the worktree**: the worktree is removed, never left behind under the data folder. Test in Task 6 (`worktree_cleanup_on_cancel` with a temp repo) and the `Drop`-free explicit cleanup path in `cancel_review` and `close_review_tab`.

---

### Task 1: Local git facts and review worktree (`git/review/local.rs`)

**Files:**
- Create: `src/git/review/local.rs`
- Modify: `src/git/review/mod.rs` (add `pub mod local;`)
- Modify: `src/git/cli.rs` (make `DEFAULT_TIMEOUT` and `NEVER` `pub(crate)` if they are not already)

**Interfaces:**
- Consumes: `git::cli::{run, run_with_codes, run_text}`, `git::refs::{remotes, RemoteInfo}`, `repo_scan::repo_key`, `review::types::{MergeRequest, Provider}`.
- Produces:
  ```rust
  /// Fakta merge lokal untuk satu MR (dihitung dari clone lokal).
  #[derive(Debug, Clone, PartialEq, Eq, Default)]
  pub struct MergeFacts {
      pub head_sha: String,
      pub target_sha: String,
      pub merge_base: String,
      /// Commit di target yang belum ada di head.
      pub behind: u64,
      /// Commit di head yang belum ada di target.
      pub ahead: u64,
      /// File konflik bila merge dilakukan sekarang; `None` = git terlalu tua
      /// untuk `merge-tree --write-tree` (tidak diketahui).
      pub conflicts: Option<Vec<String>>,
  }
  /// `refs/tabular/review/github/12` — ref lokal tempat head MR disimpan.
  pub fn local_ref(mr: &MergeRequest) -> String;
  /// Refspec fetch head MR: GitHub `+refs/pull/{n}/head:{local}`, GitLab `+refs/merge-requests/{n}/head:{local}`.
  pub fn head_refspec(provider: Provider, number: u64, local: &str) -> String;
  /// Nama remote yang URL-nya (`repo_scan::repo_key`) sama dengan `repo_key`.
  pub fn remote_for(remotes: &[RemoteInfo], repo_key: &str) -> Option<String>;
  /// Parse keluaran `git merge-tree --write-tree`: baris pertama OID tree, lalu
  /// nama file konflik sampai baris kosong. `Ok(vec![])` saat exit 0,
  /// `Ok(files)` saat exit 1, `Err(())` saat exit lain (git tua / error).
  pub fn parse_merge_tree(stdout: &str, code: i32) -> Result<Vec<String>, ()>;
  /// `Some(files)` dari `parse_merge_tree` yang `Ok`, `None` bila `Err` (git tua) — nilai `MergeFacts::conflicts`.
  pub fn conflicts_from(parsed: Result<Vec<String>, ()>) -> Option<Vec<String>>;
  /// Fetch head MR dan branch target dari `remote`; kembalikan (head_sha, target_sha).
  pub fn fetch_mr(repo: &Path, mr: &MergeRequest, remote: &str, cancel: &AtomicBool) -> Result<(String, String), GitError>;
  /// `merge-base`, `rev-list --count` dua arah, `merge-tree --write-tree`.
  pub fn merge_facts(repo: &Path, head_sha: &str, target_sha: &str) -> Result<MergeFacts, GitError>;
  /// Isi file pada `sha` (`git show sha:path`); `Ok(None)` bila file tidak ada di revisi itu.
  pub fn file_at(repo: &Path, sha: &str, path: &str) -> Result<Option<String>, GitError>;
  /// Folder worktree review: `<data_dir>/review_worktrees/<provider>-<owner>-<name>-<number>` (karakter selain `[A-Za-z0-9._-]` jadi `_`).
  pub fn worktree_dir(data_dir: &Path, mr: &MergeRequest) -> PathBuf;
  /// `git worktree add --detach <dest> <sha>`; `dest` dihapus dulu bila sudah ada.
  pub fn add_worktree(repo: &Path, sha: &str, dest: &Path) -> Result<(), GitError>;
  /// `git worktree remove --force <dest>`, lalu `remove_dir_all` bila masih ada; tidak gagal bila sudah hilang.
  pub fn remove_worktree(repo: &Path, dest: &Path);
  /// Buat/pindahkan branch lokal `review/<number>` ke head MR dan checkout (gagal bila working tree kotor: pesan git diteruskan).
  pub fn checkout_head(repo: &Path, mr: &MergeRequest, head_sha: &str) -> Result<String, GitError>;
  ```

- [ ] **Step 1: Write the failing tests** in `src/git/review/local.rs` under `#[cfg(test)]` (copy `temp_repo` from `src/git/ops.rs::tests`, return `Option`, skip when `None`):

```rust
#[test] fn refspecs_per_provider()
// head_refspec(Provider::GitHub, 12, "refs/tabular/review/github/12") == "+refs/pull/12/head:refs/tabular/review/github/12"
// head_refspec(Provider::GitLab, 7, "r") == "+refs/merge-requests/7/head:r"
// local_ref(&mr_github(12)) == "refs/tabular/review/github/12"
#[test] fn remote_matched_by_repo_key()
// remotes [origin git@github.com:org/app.git, upstream https://github.com/other/app] + "github.com/org/app" → Some("origin"); "gitlab.com/x/y" → None
#[test] fn parse_merge_tree_output()
// ("abc\n", 0) → Ok(vec![]); ("abc\nsrc/a.rs\nsrc/b.rs\n\nAuto-merging...", 1) → Ok(["src/a.rs","src/b.rs"]); ("fatal: unknown option", 129) → Err(())
#[test] fn merge_facts_unknown_conflicts_when_merge_tree_unsupported()
// parse_merge_tree("error: unknown option `write-tree'", 129) == Err(()); conflicts_from(Err(())) == None; conflicts_from(Ok(vec!["a".into()])) == Some(vec!["a".into()]); conflicts_from(Ok(vec![])) == Some(vec![])
#[test] fn facts_behind_ahead_and_conflict_in_temp_repo()
// temp repo: commit A on main; branch feat: edit file.txt line 1 → commit B; back on main: edit file.txt line 1 differently → commit C. merge_facts(repo, B, C): behind == 1, ahead == 1, merge_base == A, conflicts == Some(vec!["file.txt"]) when git ≥ 2.38 (skip the conflicts assert when None)
#[test] fn file_at_returns_none_for_missing_path()
// file_at(repo, sha, "nope.txt") == Ok(None); file_at(repo, sha, "file.txt") == Ok(Some(content))
#[test] fn worktree_add_and_remove()
// dest = temp dir; add_worktree(repo, sha, dest) → dest.join("file.txt").exists(); remove_worktree(repo, dest) → !dest.exists(); remove_worktree again does not panic
#[test] fn worktree_dir_is_sanitized()
// worktree_dir("/d", mr with repo "org/app", GitHub, 5) ends with "review_worktrees/github-org-app-5"; repo "grp/sub team/app" → "gitlab-grp-sub_team-app-5"
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib git::review::local`
Expected: compile error (module missing).

- [ ] **Step 3: Implement the functions above** in `src/git/review/local.rs`. `fetch_mr` runs `git fetch <remote> <head_refspec> +refs/heads/<target>:refs/tabular/review/<provider>/<n>-target` with the job's `cancel` and a 120 s timeout, then `rev-parse` both local refs. `merge_facts` runs `merge-base`, `rev-list --count head..target` (behind), `rev-list --count target..head` (ahead), then `run_with_codes(.., &["merge-tree", "--write-tree", "--name-only", target, head], .., &[0, 1, 128, 129])` and feeds `parse_merge_tree`. `checkout_head` runs `branch -f review/<n> <sha>` then `checkout review/<n>` and returns the branch name.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib git::review::local`
Expected: all PASS (git-dependent tests skip gracefully when git is absent).

- [ ] **Step 5: Commit**

```bash
git add src/git/review/local.rs src/git/review/mod.rs src/git/cli.rs
git commit -m "feat(git-review): local merge facts, MR head fetch and review worktree

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 2: SQL and DDL found in the diff (`git/review/sql_in_diff.rs`)

**Files:**
- Create: `src/git/review/sql_in_diff.rs`
- Modify: `src/git/review/mod.rs` (add `pub mod sql_in_diff;`)

**Interfaces:**
- Consumes: `review::types::ChangedFile`, `connection::sql::split_sql_segments`.
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum SqlKind { Select, Insert, Update, Delete, Ddl, Other }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct SqlSnippet {
      pub file: String,
      /// Nomor baris di file baru (dari header hunk `@@ -a,b +c,d @@`).
      pub line: usize,
      pub sql: String,
      pub kind: SqlKind,
  }
  pub const MAX_SNIPPETS: usize = 60;
  pub const MAX_SNIPPET_CHARS: usize = 2_000;
  /// Statement SQL pada baris yang ditambah: isi file `.sql` dipecah per statement;
  /// di file kode, literal string (', ", `, """, ''') yang diawali kata kunci SQL.
  pub fn extract_sql(files: &[ChangedFile]) -> Vec<SqlSnippet>;
  /// Path yang lazim untuk migrasi skema.
  pub fn is_migration_path(path: &str) -> bool;
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum DdlKind { CreateTable, DropTable, RenameTable, AddColumn, DropColumn, RenameColumn, AlterColumnType, CreateIndex, DropIndex, Other }
  impl DdlKind { pub fn is_breaking(self) -> bool; pub fn label(self) -> &'static str; }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct DdlChange { pub file: String, pub line: usize, pub kind: DdlKind, pub table: String, pub column: Option<String> }
  /// DDL dari snippet SQL (`CREATE/ALTER/DROP TABLE`, `CREATE/DROP INDEX`, `RENAME`); kutip `"`, `` ` ``, `[]` dibuang, `IF [NOT] EXISTS` dilewati, prefix schema dipertahankan.
  pub fn ddl_changes(snippets: &[SqlSnippet]) -> Vec<DdlChange>;
  /// DDL dari migrasi ORM pada baris yang ditambah: Rails `remove_column :t, :c` / `rename_column` / `drop_table`, Alembic `op.drop_column('t', 'c')` / `op.drop_table`, Knex/TypeORM `dropColumn('c')` dalam `table('t')`/`alterTable('t')`, Prisma `migration.sql` sudah tertangkap `extract_sql`.
  pub fn orm_ddl_changes(files: &[ChangedFile]) -> Vec<DdlChange>;
  ```
  Breaking kinds: `DropTable`, `RenameTable`, `DropColumn`, `RenameColumn`, `AlterColumnType`.

- [ ] **Step 1: Write the failing tests** (`#[cfg(test)]`, helper `file(name, patch)` building a `ChangedFile` with `FileStatus::Modified`):

```rust
#[test] fn sql_file_added_statements_are_split_with_line_numbers()
// patch "@@ -0,0 +1,3 @@\n+ALTER TABLE orders DROP COLUMN legacy_flag;\n+CREATE INDEX ix ON orders(customer_id);\n+-- note" in "db/migrations/0012_x.sql" → 2 snippets, lines 1 and 2, kinds Ddl, Ddl
#[test] fn string_literal_sql_in_code_is_found()
// patch "+  const q = `SELECT id, total FROM orders WHERE id = $1`;\n+  log('SELECT nothing here is text');\n+  const s = \"hello SELECT\";" in "src/orders.ts" → exactly 2 snippets, both Select (a literal counts when its trimmed content starts with a keyword; "hello SELECT" does not)
#[test] fn removed_lines_and_context_are_ignored()
// "-DELETE FROM t;" and " SELECT 1" produce nothing
#[test] fn snippet_caps_apply()
// 70 added SELECT lines → exactly MAX_SNIPPETS snippets; a 5,000-char literal is truncated to MAX_SNIPPET_CHARS
#[test] fn migration_paths()
// true: "db/migrate/2024_add.rb", "migrations/0001_init.py", "prisma/migrations/x/migration.sql", "src/main/resources/db/changelog/v2.xml", "alembic/versions/ab12.py"; false: "src/orders.rs", "docs/migrations.md"
#[test] fn ddl_kinds_and_identifiers()
// "ALTER TABLE `orders` DROP COLUMN IF EXISTS \"legacy_flag\"" → DropColumn, table "orders", column Some("legacy_flag")
// "ALTER TABLE public.orders RENAME COLUMN a TO b" → RenameColumn, table "public.orders", column Some("a")
// "ALTER TABLE orders ALTER COLUMN total TYPE numeric(12,2)" and "ALTER TABLE orders MODIFY total DECIMAL(12,2)" → AlterColumnType, column Some("total")
// "DROP TABLE IF EXISTS [dbo].[Audit]" → DropTable, table "dbo.Audit"
// "ALTER TABLE orders RENAME TO orders_v2" → RenameTable
// "CREATE TABLE IF NOT EXISTS items (…)" → CreateTable; "CREATE UNIQUE INDEX ix ON items(a)" → CreateIndex, table "items"; "DROP INDEX ix ON items" → DropIndex
// breaking: DropColumn, RenameColumn, DropTable, RenameTable, AlterColumnType are is_breaking(); AddColumn, CreateIndex are not
#[test] fn orm_migrations()
// Rails "+    remove_column :orders, :legacy_flag" → DropColumn orders/legacy_flag; Alembic "+    op.drop_column('orders', 'legacy_flag')" → same; "+    op.drop_table('audit')" → DropTable
// Knex "+  await knex.schema.alterTable('orders', (t) => {\n+    t.dropColumn('legacy_flag');" → DropColumn orders/legacy_flag
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib git::review::sql_in_diff`
Expected: compile error.

- [ ] **Step 3: Implement** `src/git/review/sql_in_diff.rs`. Hunk line tracking: parse `@@ -a[,b] +c[,d] @@`, count `+` and ` ` lines. Keyword set for literals: `SELECT INSERT UPDATE DELETE CREATE ALTER DROP TRUNCATE WITH MERGE`. Kind from the first keyword (`WITH` → Select; `CREATE/ALTER/DROP/TRUNCATE` → Ddl; `MERGE` → Other). For `.sql` files, join added lines into one text and split with `split_sql_segments`; the snippet line is the line of the segment's first non-blank char. Multi-line literals in code: join consecutive added lines while the opening quote is unclosed (cap at 40 lines).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib git::review::sql_in_diff`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/git/review/sql_in_diff.rs src/git/review/mod.rs
git commit -m "feat(git-review): extract SQL statements and schema DDL from a merge request diff

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 3: Schema snapshot from the cache and SQL lint (`agent/schema_snapshot.rs`)

**Files:**
- Create: `src/agent/schema_snapshot.rs`
- Modify: `src/agent/mod.rs` (add `pub mod schema_snapshot;`)
- Modify: `src/query_diagnostics/mod.rs` (add `pub fn dialect_for_type`)
- Modify: `src/editor_autocomplete_new.rs:892-910` (`dialect_for` delegates to `dialect_for_type`)

**Interfaces:**
- Consumes: `query_diagnostics::SchemaSnapshot`, `query_diagnostics::lint::check_text(sql, dialect, &snapshot) -> Vec<LintMessage>`, `models::structs::ForeignKey`, `autocomplete::lexer::Dialect`, `models::enums::DatabaseType`.
- Produces:
  ```rust
  // src/query_diagnostics/mod.rs
  /// Dialek SQL untuk jenis koneksi; `None` untuk Redis/MongoDB/HTTP. Plugin: lewat `driver_api::query::dialect_family`.
  pub fn dialect_for_type(t: &DatabaseType) -> Option<Dialect>;

  // src/agent/schema_snapshot.rs
  /// Snapshot skema dari cache lokal (`table_cache`, `column_cache`, `foreign_key_cache`), tanpa jaringan.
  /// `tables == None` bila cache kosong untuk koneksi+database ini (lint "tabel tidak ada" dilewati).
  /// Kunci `columns` lowercase: nama penuh dan nama pendek. `indexes` tetap `None`.
  pub async fn cached_snapshot(pool: &SqlitePool, connection_id: i64, database: &str) -> SchemaSnapshot;
  /// Nama tabel/view di cache untuk koneksi+database (apa adanya).
  pub async fn cached_table_names(pool: &SqlitePool, connection_id: i64, database: &str) -> Vec<String>;
  /// Database default koneksi di cache: `database_name` paling sering di `table_cache` bila `preferred` kosong/tidak ada.
  pub async fn cached_database(pool: &SqlitePool, connection_id: i64, preferred: Option<&str>) -> Option<String>;
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct SqlFinding { pub file: String, pub line: usize, pub code: Option<DiagCode>, pub severity: LintSeverity, pub message: String }
  /// Lint setiap snippet dengan `check_text`; hanya `Warning`/`Error`, maksimal `max` temuan.
  pub fn lint_snippets(snippets: &[(String, usize, String)], dialect: Dialect, snapshot: &SchemaSnapshot, max: usize) -> Vec<SqlFinding>;
  ```

- [ ] **Step 1: Write the failing tests** in `src/agent/schema_snapshot.rs` (`#[cfg(test)]`, `#[tokio::test]` where async; fixture `async fn pool() -> SqlitePool` creating `sqlite::memory:` and running the three `CREATE TABLE IF NOT EXISTS` statements from `src/sidebar_database.rs:1713,1714,1719`, then inserting `orders(id, customer_id, total)` and `customers(id, name)` with FK `orders.customer_id → customers.id` for connection 1 / database "shop"):

```rust
#[tokio::test] async fn snapshot_has_tables_columns_and_fks()
// tables == Some(["customers","orders"]) (sorted); columns["orders"] == ["id","customer_id","total"]; columns contains key "orders" also when table_name stored as "public.orders" (insert one such row for connection 2 and check columns["orders"] and columns["public.orders"]); foreign_keys.len() == 1
#[tokio::test] async fn empty_cache_gives_unknown_tables()
// connection 99 → tables == None, columns empty
#[tokio::test] async fn cached_database_prefers_given_then_most_common()
// preferred Some("shop") → Some("shop"); Some("nope") → Some("shop"); connection 99 → None
#[test] fn dialect_for_type_matches_old_mapping()
// PostgreSQL → Some(Postgres), MySQL → Some(MySql), SQLite → Some(Sqlite), MsSQL → Some(MsSql), Redis/MongoDB/ApiHttp → None
#[tokio::test] async fn lint_reports_unknown_column_and_delete_without_where()
// snippets: ("a.sql", 3, "SELECT nope FROM orders"), ("b.sql", 9, "DELETE FROM orders") with Dialect::Postgres and the fixture snapshot → findings contain code Some(DiagCode::UnknownColumn) at a.sql:3 and Some(DiagCode::DeleteWithoutWhere) at b.sql:9; max = 1 → exactly 1 finding
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib agent::schema_snapshot && cargo test --lib query_diagnostics::tests::dialect`
Expected: compile error.

- [ ] **Step 3: Implement.** Move the body of `editor_autocomplete_new::dialect_for`'s `match conn.connection_type` into `query_diagnostics::dialect_for_type` and call it from `dialect_for` (keep the `None` connection → `Some(Dialect::Generic)` behaviour there). Implement `cached_snapshot` with three `sqlx::query_as` reads (`table_type IN ('table','view')`), `cached_table_names`, `cached_database` (`GROUP BY database_name ORDER BY COUNT(*) DESC LIMIT 1`), `lint_snippets` filtering `severity != Info`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib agent::schema_snapshot && cargo test --lib query_diagnostics && cargo test --lib editor_autocomplete`
Expected: PASS, including existing diagnostics tests.

- [ ] **Step 5: Commit**

```bash
git add src/agent/schema_snapshot.rs src/agent/mod.rs src/query_diagnostics/mod.rs src/editor_autocomplete_new.rs
git commit -m "feat(agent): schema snapshot from the local cache and SQL lint for review snippets

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 4: API impact — routes, saved requests, suites and flows (`git/review/api_impact.rs`)

**Files:**
- Create: `src/git/review/api_impact.rs`
- Modify: `src/git/review/mod.rs` (add `pub mod api_impact;`)

**Interfaces:**
- Consumes: `repo_endpoints::{scan_file, route_key, RouteHit}`, `http_collection::{HttpWorkspace, HttpFolder, SavedRequest, all_folders}`, `HttpFolder::repo_key()`, `http_tests::{HttpTestSuite, HttpTestStep}`, `business_flows::{BusinessFlowSet, BusinessFlow, FlowRequest}`, `http_collection::extract_endpoint_url(raw_url) -> String` (path of a URL).
- Produces:
  ```rust
  #[derive(Debug, Clone, Default, PartialEq)]
  pub struct RouteDelta {
      pub added: Vec<RouteHit>,
      pub removed: Vec<RouteHit>,
      /// Route yang tetap ada tetapi file-nya berubah.
      pub touched: Vec<RouteHit>,
  }
  impl RouteDelta { pub fn is_empty(&self) -> bool; pub fn keys(&self) -> HashSet<String> /* route_key of all three */; }
  /// `files`: (path relatif, isi di base, isi di head); `None` = file tidak ada di revisi itu. Hanya file ber-ekstensi kode yang dipindai.
  pub fn route_delta(files: &[(String, Option<String>, Option<String>)]) -> RouteDelta;
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct EndpointRef { pub folder: String, pub request_id: String, pub name: String, pub method: String, pub path: String, pub tables: Vec<String> }
  /// Request tersimpan di folder yang `repo_key()` == `repo_key` yang `source` file-nya berubah, atau `route_key(method, route|path(url))` ∈ `delta.keys()`.
  pub fn affected_requests(workspaces: &[HttpWorkspace], repo_key: &str, changed_files: &[String], delta: &RouteDelta) -> Vec<EndpointRef>;
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum CoverageKind { Suite, Flow }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct CoverageRef { pub kind: CoverageKind, pub id: String, pub name: String, pub project_id: Option<String>, pub matched_steps: usize }
  /// Suite yang punya langkah HTTP ke salah satu endpoint (`route_key` dari `request.route` atau path URL) atau ke route yang dihapus.
  pub fn covering_suites(suites: &[HttpTestSuite], endpoints: &[EndpointRef], delta: &RouteDelta) -> Vec<CoverageRef>;
  pub fn covering_flows(set: &BusinessFlowSet, endpoints: &[EndpointRef], delta: &RouteDelta) -> Vec<CoverageRef>;
  /// Peringatan "route dihapus masih dipakai": `"DELETE /orders/{id} was removed but suite \"Checkout\" (2 steps) and flow \"Order to cash\" still call it"`.
  pub fn removed_routes_in_use(delta: &RouteDelta, suites: &[CoverageRef], flows: &[CoverageRef], steps_by_route: &HashMap<String, Vec<String>>) -> Vec<String>;
  ```
  Where `steps_by_route` maps `route_key` → names of suites/flows that call it; build it in `covering_*` via a helper `pub fn route_users(suites, set) -> HashMap<String, Vec<String>>` and expose that too.

- [ ] **Step 1: Write the failing tests** (`#[cfg(test)]`; use Express-style sources since `scan_file` supports them: `app.get('/orders/:id', h)`):

```rust
#[test] fn route_delta_added_removed_touched()
// base "app.get('/a', h); app.delete('/orders/:id', h)" head "app.get('/a', h); app.post('/b', h)" in "src/r.js" → added [POST /b], removed [DELETE /orders/{id}], touched [GET /a]; a ".md" file with routes in it is ignored; (path, None, Some(..)) = new file: all added
#[test] fn affected_requests_by_source_file_and_route()
// workspace with folder repo_url "https://github.com/org/app" (repo_key "github.com/org/app"), requests: r1 source Some("src/r.js:3") route Some("/a") method GET; r2 source Some("src/other.js:1") route Some("/b") POST; r3 in a folder with another repo → changed_files ["src/r.js"], delta added POST /b → [r1 (by file), r2 (by route)], never r3; order by folder then name
#[test] fn covering_suites_and_flows_match_route_keys()
// suite with steps: GET http://x/a (via url, no route), POST /b (route) and a DB step → covering_suites → 1 ref with matched_steps 2; flow set with flow steps GET /a → covering_flows → 1 ref
#[test] fn removed_route_used_by_suite_is_reported()
// delta removed DELETE /orders/{id}; suite "Checkout" has 2 steps DELETE /orders/{{id}} → one warning containing "DELETE /orders/{id}", "Checkout" and "2 steps"; a removed route nobody calls → no warning
```
`{{id}}` in a step URL must be matched as a path parameter: normalise `{{var}}` to `{var}` before `route_key`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib git::review::api_impact`
Expected: compile error.

- [ ] **Step 3: Implement** `src/git/review/api_impact.rs`. Reuse `repo_endpoints::CODE_EXTS` (make it `pub(crate)` if private). Walk `HttpFolder.children` recursively.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib git::review::api_impact`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/git/review/api_impact.rs src/git/review/mod.rs src/repo_endpoints.rs
git commit -m "feat(git-review): route delta, affected saved requests and test coverage for a merge request

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 5: Insights aggregate, warnings, Markdown and prompt (`git/review/insights.rs`, `prompt.rs`)

**Files:**
- Create: `src/git/review/insights.rs`
- Modify: `src/git/review/mod.rs` (add `pub mod insights;`)
- Modify: `src/git/review/prompt.rs` (new prompt builders)

**Interfaces:**
- Consumes: Tasks 1–4; `agent::core::HeadlessSession::{new, with_app_dir, table_context}`, `agent::context::{ContextRequest, ContextOptions}`, `agent::schema_snapshot::*`, `http_collection::load_workspaces`, `http_tests::load_project_suites`, `business_flows::load_set`, `repo_endpoints::redact_code_secrets`, `runtime::block_on`.
- Produces:
  ```rust
  /// Koneksi project yang dipakai untuk korelasi database.
  #[derive(Debug, Clone)]
  pub struct ReviewConnection { pub id: i64, pub name: String, pub db_type: DatabaseType, pub database: Option<String> }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct TableTouch { pub table: String, pub connection_id: i64, pub connection_name: String, /// "ddl", "sql", "code"
      pub via: Vec<&'static str> }
  #[derive(Debug, Clone, Default)]
  pub struct ReviewInsights {
      pub local: Option<MergeFacts>,
      /// Alasan bila `local` kosong ("No local clone…", error fetch).
      pub local_note: Option<String>,
      pub sql: Vec<SqlSnippet>,
      pub ddl: Vec<DdlChange>,
      pub lint: Vec<SqlFinding>,
      pub tables: Vec<TableTouch>,
      /// Markdown dari `table_context` (relasi, index, endpoint, proses, history) untuk tabel tersentuh; sudah disamarkan.
      pub schema_context: String,
      pub routes: RouteDelta,
      pub endpoints: Vec<EndpointRef>,
      pub coverage: Vec<CoverageRef>,
      pub warnings: Vec<String>,
      pub elapsed_ms: u64,
  }
  pub struct InsightsInput {
      pub mr: MergeRequest,
      pub files: Vec<ChangedFile>,
      pub repo_key: String,
      pub repo_path: Option<PathBuf>,
      pub gitlab_host: String,
      pub data_dir: PathBuf,
      pub cache_pool: Option<SqlitePool>,
      pub connections: Vec<ReviewConnection>,
      pub project_id: Option<String>,
      pub local_checks: bool,
  }
  pub const MAX_INSIGHTS_CHARS: usize = 20_000;
  pub const MAX_LINT_FINDINGS: usize = 40;
  /// Nama tabel cache yang disebut di baris +/- diff (token identifier ≥ 3 huruf, tanpa peka huruf, nama pendek juga cocok).
  pub fn tables_in_diff(files: &[ChangedFile], cached: &[String]) -> Vec<String>;
  /// Aturan peringatan (urutan tetap): konflik; behind > 50; DDL breaking (+ endpoint yang membaca tabel itu); route dihapus yang masih dipakai; lint Error.
  pub fn warnings(i: &ReviewInsights) -> Vec<String>;
  /// Markdown untuk prompt dan kartu: bagian "Merge status", "Schema changes", "SQL findings", "Tables touched", "API changes", "Tests covering this change", "Warnings"; dipotong di `max_chars` dengan baris "… (insights truncated)".
  pub fn to_markdown(i: &ReviewInsights, max_chars: usize) -> String;
  /// Orkestrasi headless; blocking, dipanggil dari thread latar. Tidak pernah panic; setiap sumber yang gagal menjadi catatan, bukan error.
  pub fn build_insights(input: InsightsInput, cancel: &AtomicBool) -> ReviewInsights;

  // prompt.rs
  /// Seperti `review_system_prompt` + bagian "## Database impact", "## API impact", "## Tests to run" sebelum Recommendation; `repo_readable` menambah kalimat bahwa file di direktori kerja adalah kode MR pada head dan boleh dibaca (Read/Grep/Glob), tanpa menjalankan perintah atau mengubah file.
  pub fn review_system_prompt_with(language: &str, repo_readable: bool) -> String;
  /// `review_user_prompt` + blok "## Tabular checks" berisi `insights_md` (kosong = tanpa blok).
  pub fn review_user_prompt_with(mr: &MergeRequest, files: &[ChangedFile], insights_md: &str) -> String;
  ```
  `build_insights` order: (1) `extract_sql`, `ddl_changes`, `orm_ddl_changes`; (2) if `local_checks && repo_path` exists: `refs::remotes` → `remote_for` → `fetch_mr` → `merge_facts`, else `local_note`; (3) `route_delta` from `local::file_at` at merge_base/head for changed code files (only with `local`; without it, scan `patch` added lines as head text and removed lines as base text so added/removed routes still appear); (4) `affected_requests`, `covering_suites` (`load_project_suites(project_id)`), `covering_flows` (`load_set(project_id)`); (5) per connection with `dialect_for_type` = Some and `cache_pool`: `cached_database`, `cached_table_names`, `tables_in_diff` ∪ DDL tables ∪ endpoint `tables` → `TableTouch`; `cached_snapshot` → `lint_snippets`; (6) `table_context` for the first connection with touched tables (`ContextRequest { tables: touched (≤ MAX_FOCUS_TABLES), options: ContextOptions { api: true, git: false, history: true, code_snippets: false, project_id } }`) → `schema_context = redact_code_secrets(bundle.markdown)`; (7) `warnings`.

- [ ] **Step 1: Write the failing tests** (`#[cfg(test)]`; pure tests only, no git, no pool, except one using the Task 3 fixture pattern):

```rust
#[test] fn tables_in_diff_matches_cached_names_case_insensitively()
// patch "+ repo.find(Orders).where('customer_id')\n- old shop.Customers" cached ["public.orders","customers","id"] → ["customers","public.orders"] (sorted, "id" never matched: length 2)
#[test] fn insights_without_local_repo_have_note_and_no_merge_facts()
// build_insights(InsightsInput { repo_path: None, cache_pool: None, connections: vec![], local_checks: true, files: [sql migration file] .. }) → local == None, local_note == Some("No local clone of this repository on this computer"), ddl.len() == 1, warnings mention the breaking DDL
#[test] fn warning_for_breaking_ddl_on_table_with_endpoints()
// insights with ddl [DropColumn orders.legacy_flag] and endpoints [GET /orders tables ["orders"], GET /health tables []] → one warning containing "orders", "legacy_flag" and "GET /orders"; AddColumn → no warning
#[test] fn warnings_order_and_conflicts()
// local Some(conflicts Some(["a.rs"]), behind 80) → warnings[0] contains "1 conflicting file", warnings[1] contains "80 commits behind"
#[test] fn markdown_sections_and_truncation()
// to_markdown(full) contains "## Merge status", "## Schema changes", "## API changes", "## Tests covering this change"; to_markdown(i, 300) ends with "… (insights truncated)" and len ≤ 300 + that suffix
#[test] fn prompts_include_checks_and_repo_access()
// review_user_prompt_with(mr, files, "## Warnings\n- x") contains "## Tabular checks" and "- x"; with "" does not contain "Tabular checks"
// review_system_prompt_with("English", true) contains "Read, Grep" and "Do not run commands"; with false does not contain "working directory"
// both system prompts still contain "## Database impact", "## API impact", "## Tests to run" and the three recommendation markers (parse_recommendation still works on a reply)
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib git::review::insights && cargo test --lib git::review::prompt`
Expected: compile error.

- [ ] **Step 3: Implement** `insights.rs` and the two prompt functions. Keep `review_system_prompt`/`review_user_prompt` as thin wrappers (`_with(language, false)` / `_with(mr, files, "")`) so existing callers and tests stay valid. In `build_insights`, wrap each stage in its own block that pushes to `local_note`/`warnings` on error and checks `cancel` between stages; use `crate::runtime::block_on` for the async cache and `table_context` calls.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --lib git::review`
Expected: PASS (all review modules).

- [ ] **Step 5: Commit**

```bash
git add src/git/review/insights.rs src/git/review/prompt.rs src/git/review/mod.rs
git commit -m "feat(git-review): merge request insights (merge status, schema, SQL, API, coverage) and review prompt with checks

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 6: Background job, settings and worktree lifetime (`git_jobs.rs`, `git/repos.rs`)

**Files:**
- Modify: `src/git/repos.rs:103-135` (`GitSettings` fields)
- Modify: `src/window_egui/git_jobs.rs` (`GitTabState`, `ReviewRun`, `JobResult`, `apply`, `start_review`, `cancel_review`, `poll_reviews`, new fns)

**Interfaces:**
- Consumes: Task 5 `build_insights`, `InsightsInput`, `ReviewConnection`, `to_markdown`, `review_system_prompt_with`, `review_user_prompt_with`; Task 1 `worktree_dir`, `add_worktree`, `remove_worktree`, `fetch_mr`, `checkout_head`; `project_ui::project_connection_ids`, `git_jobs::active_project`, `t.connections` (`ConnectionConfig { id: Option<i64>, name, connection_type, database, .. }`), `t.db_pool: Option<Arc<SqlitePool>>`, `config::get_data_dir`, `ai_assistant::{chat_backend_for, backend_label_for, backend_ready_for, start_chat_in, ChatWorkspace}`, `Tabular::{enabled_chat_targets, effective_default_target, target_enabled}`.
- Produces:
  ```rust
  // GitSettings (serde(default) on all)
  /// Backend AI untuk review MR; `None` = default AI Assistant.
  pub review_target: Option<crate::config::ChatTarget>,
  /// Fetch head MR ke clone lokal dan hitung konflik/behind.
  #[serde(default = "yes")] pub review_local_checks: bool,
  /// Agen CLI boleh membaca kode MR lewat worktree sementara.
  #[serde(default = "yes")] pub review_worktree: bool,

  // GitTabState
  pub insights: Option<std::sync::Arc<ReviewInsights>>,
  pub insights_loading: bool,
  pub insights_error: Option<String>,
  pub show_insights: bool, // default true
  pub insights_cancel: Arc<AtomicBool>,

  // ReviewRun
  /// Worktree yang dibuat untuk review ini: (repo, dest); dihapus saat selesai/batal.
  pub worktree: Option<(PathBuf, PathBuf)>,

  // JobResult
  MrInsights { tab_id: usize, res: Result<ReviewInsights, String> },
  MrCheckout { key: String, res: Result<String, GitError> },

  // git_jobs.rs
  /// Target review efektif: `settings.review_target` bila masih enabled, else `effective_default_target()`.
  pub fn review_target(t: &Tabular) -> ChatTarget;
  /// Entri repository lokal untuk MR ini (kunci `host/full_name`, `RepoEntry.path` ada di disk).
  pub fn local_repo_for(t: &Tabular, mr: &MergeRequest) -> Option<(String, PathBuf)>;
  /// Koneksi project aktif yang berdialek SQL, untuk korelasi database.
  pub fn review_connections(t: &Tabular) -> Vec<ReviewConnection>;
  pub fn start_insights(t: &mut Tabular, tab_id: usize, st: &mut GitTabState);
  pub fn start_checkout(t: &mut Tabular, st: &GitTabState);
  /// Hapus worktree review tab ini (dipanggil `cancel_review`, akhir `poll_reviews`, dan saat tab MR ditutup).
  pub fn drop_review_worktree(t: &mut Tabular, tab_id: usize);
  ```
  Behaviour: `apply(JobResult::MrDetails Ok)` calls `start_insights`. `start_review` uses `review_target(t)`; if the target is `ChatTarget::Cli(_)`, `settings.review_worktree`, and `local_repo_for` returns a path with `st.insights` holding `local.head_sha`, it creates the worktree **in the spawned review thread** (not on the UI thread): spawn a thread that calls `add_worktree` then `start_chat_in(.., ChatWorkspace { cwd: Some(dest), allowed_tools: vec!["Read","Grep","Glob"], without_mcp: true })` and forwards events; on `start_chat_in` error, remove the worktree. Simplest form: the thread owns an inner `mpsc` from `start_chat_in` and re-sends every `AgentEvent` to the `ReviewRun.rx` channel. `poll_reviews` on finish → `drop_review_worktree` (spawn `remove_worktree` via `t.git.spawn`, result ignored but logged). Closing an MR tab must call `cancel_review` then `drop_review_worktree` and set `st.insights_cancel`: add `pub fn on_tab_closed(t: &mut Tabular, tab_id: usize)` in `git_jobs.rs` and call it from `editor::close_tab` (`src/editor.rs:384`) for a tab whose `git_state.is_some()`, before the tab is removed (today nothing cleans `t.git.reviews` or `t.git.graphs` there; remove both entries in the hook).

- [ ] **Step 1: Write the failing tests** (unit tests in `git_jobs.rs` `#[cfg(test)]`, pure helpers only; the git-dependent cleanup test lives in `local.rs` already — add it there):

```rust
// src/git/review/local.rs tests (append):
#[test] fn worktree_cleanup_on_cancel()
// add_worktree then remove_worktree twice in a row; also remove_worktree on a dest that was never added → no panic, dest absent

// src/window_egui/git_jobs.rs tests:
#[test] fn review_target_falls_back_when_disabled()
// pure fn `pick_review_target(saved: Option<ChatTarget>, enabled: &[ChatTarget], default: ChatTarget) -> ChatTarget`: saved Some(Cli(ClaudeCode)) ∈ enabled → it; saved Some(Cli(GeminiCli)) ∉ enabled → default; None → default
#[test] fn settings_default_review_fields()
// serde_json::from_str::<GitSettings>("{}") → review_target None, review_local_checks true, review_worktree true
```
Implement `review_target(t)` as `pick_review_target(t.git.store.settings.review_target, &t.enabled_chat_targets(), t.effective_default_target())`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib window_egui::git_jobs && cargo test --lib git::repos`
Expected: compile error / failures.

- [ ] **Step 3: Implement** the fields, `JobResult` variants, `apply` arms (`MrInsights` → `with_tab_state` set `insights`, `insights_loading = false`, error → `insights_error`; `MrCheckout` → toast success with branch name or `describe(e)` error, then `refresh_status`), `start_insights` (collects `InsightsInput` on the UI thread: `mr`, `files`, `repo_key` = `format!("{host}/{full_name}")` with host from provider / `gitlab_host`, `repo_path`, `gitlab_host`, `data_dir`, `cache_pool = t.db_pool.as_deref().cloned()`, `review_connections(t)`, `active_project(t).map(|(id,_)| id)`, `local_checks`; then `t.git.spawn(move || JobResult::MrInsights { tab_id, res: Ok(build_insights(input, &cancel)) })`), `start_review` changes, `cancel_review` + `drop_review_worktree`, `on_tab_closed`.

- [ ] **Step 4: Verify**

Run: `cargo test --lib window_egui::git_jobs && cargo test --lib git:: && cargo clippy --all-targets -- -D warnings`
Expected: PASS, clippy clean.

- [ ] **Step 5: Commit**

```bash
git add src/git/repos.rs src/window_egui/git_jobs.rs src/git/review/local.rs
git commit -m "feat(git-review): insights job per merge request tab, review backend setting, worktree lifetime

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 7: Insights card, backend picker and preferences (`git_review_insights.rs`, `git_review_view.rs`, `git_prefs.rs`)

**Files:**
- Create: `src/window_egui/git_review_insights.rs`
- Modify: `src/window_egui/git_review_view.rs` (`render_mr` layout, `render_ai_panel` header)
- Modify: `src/window_egui/git_prefs.rs:163-190` ("AI review" section)
- Modify: `src/window_egui/mod.rs` (register the new module)

**Interfaces:**
- Consumes: Task 6 state and fns; `integration_test_ui::open_suite(t, suite_id)`; `style::{render_badge, theme_warning, theme_danger, theme_success, theme_muted_text, btn_secondary}`; icons (all exist in `egui_icons::icons`): `ICON_SOURCE_MERGE` (Merge row), `ICON_SCHEMA` (Schema), `ICON_DATABASE` (SQL), `ICON_TABLE` (Tables), `ICON_API` (API), `ICON_FACT_CHECK` (Tests), `ICON_WARNING` (warnings), `ICON_REFRESH` (Refresh checks), `ICON_SOURCE_BRANCH` (Check out branch); run `cargo test --test ui_glyph_coverage` after adding them.
- Produces:
  ```rust
  /// Kartu "Review checks" di tab MR: peringatan, lalu baris Merge / Schema / SQL / Tables / API / Tests; tombol Refresh checks dan Check out branch.
  pub fn render_insights(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState);
  /// Satu baris ringkas untuk header tab (mis. "2 conflicts · 1 breaking DDL · 3 endpoints").
  pub fn summary_line(i: &ReviewInsights) -> String;
  ```
  Layout: `render_mr` puts the card between the header and the three-column body, collapsible (`st.show_insights`), max height 220 px with its own `ScrollArea`. Rows: **Merge**: "Clean merge · 3 ahead · 1 behind" / "2 conflicting files" (danger) / "behind by N" (warning when > 50) / `local_note` muted; **Schema**: `N schema changes (M breaking)` with the DDL list `kind table.column (file:line)`; **SQL**: `N statements · M findings` with findings `file:line: message`; **Tables**: badges per table with the connection name on hover; **API**: `+a −r ~t routes` then affected requests `METHOD path (folder)`; **Tests**: each `CoverageRef` with **Open** (`open_suite` for suites; flows show as text with the project name). Buttons: **Refresh checks** (`start_insights`), **Check out branch** enabled when `local` is `Some` (`start_checkout`), both via `style::btn_secondary`. While `insights_loading`: spinner + "Checking merge, schema and API impact…". `insights_error` in danger colour.
  AI panel header: before "Analyze with AI", a `ComboBox` with id `("git_review_target", tab_id)` whose items are `t.enabled_chat_targets()` labelled by `backend_label_for(t, target)`; selecting writes `settings.review_target = Some(target)` and calls `t.git.save_store()` (error → toast). The "Backend: …" line uses `review_target(t)`. The hint line for a CLI target reads "The agent can read the merge request's code in a temporary read-only checkout." when `review_worktree` and a local repo exist, else "The agent gets the diff and Tabular's checks."
  Preferences > Git > "AI review": add the same backend combo ("Backend for merge reviews", first item "Same as AI Assistant" = `None`), checkbox "Fetch the request into the local clone to check conflicts" (`review_local_checks`), checkbox "Let CLI agents read the request's code (temporary checkout)" (`review_worktree`).

- [ ] **Step 1: Write the failing test** for the pure helper in `git_review_insights.rs`:

```rust
#[test] fn summary_line_lists_non_zero_parts()
// insights with conflicts Some(["a","b"]), ddl 1 breaking, endpoints 3 → "2 conflicts · 1 breaking schema change · 3 endpoints"; empty insights → "No findings"
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --lib window_egui::git_review_insights`
Expected: compile error.

- [ ] **Step 3: Implement** the card, the AI panel combo, and the preferences section.

- [ ] **Step 4: Verify**

Run: `cargo test --lib window_egui::git_review_insights && cargo test --test ui_glyph_coverage && cargo test --test ui_english_strings && cargo clippy --all-targets -- -D warnings`
Expected: PASS. Then `cargo run` once, open a merge request tab, confirm the card renders with icons (not boxes) and the combo switches the "Backend:" line.

- [ ] **Step 5: Commit**

```bash
git add src/window_egui/git_review_insights.rs src/window_egui/git_review_view.rs src/window_egui/git_prefs.rs src/window_egui/mod.rs
git commit -m "feat(git-review): review checks card, per-review backend picker and Git preferences

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 8: Approve and Request changes on the provider (`github.rs`, `gitlab.rs`, actions row)

**Files:**
- Modify: `src/git/review/github.rs` (after `post_comment`)
- Modify: `src/git/review/gitlab.rs` (after `post_note`)
- Modify: `src/git/review/mod.rs` (`pub fn submit_verdict`)
- Modify: `src/git/review/types.rs` (`Verdict`)
- Modify: `src/window_egui/git_jobs.rs` (`MrConfirm::{Approve, RequestChanges}`, `mr_action`)
- Modify: `src/window_egui/git_review_view.rs` (`render_actions`, `render_confirm`)

**Interfaces:**
- Produces:
  ```rust
  // types.rs
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum Verdict { Approve, RequestChanges }
  impl Verdict { pub fn label(self) -> &'static str /* "Approve" | "Request changes" */; }
  // github.rs
  /// Body `POST /repos/{repo}/pulls/{n}/reviews`: `{"event": "APPROVE"|"REQUEST_CHANGES", "body": body}`; `body` kosong dihilangkan untuk APPROVE.
  pub fn review_body(verdict: Verdict, body: &str) -> serde_json::Value;
  pub fn submit_review(token: &str, mr: &MergeRequest, verdict: Verdict, body: &str) -> Result<(), GitError>;
  // gitlab.rs
  /// Approve: `POST /projects/{id}/merge_requests/{iid}/approve` lalu note bila `body` tidak kosong; Request changes: `POST .../unapprove` (409 diabaikan) lalu note wajib dengan awalan "**Changes requested**\n\n".
  pub fn submit_review(token: &str, base_url: &str, mr: &MergeRequest, verdict: Verdict, body: &str) -> Result<(), GitError>;
  pub fn request_changes_note(body: &str) -> String;
  // mod.rs
  pub fn submit_verdict(access: &ProviderAccess, mr: &MergeRequest, verdict: Verdict, body: &str) -> Result<(), GitError>;
  ```
  UI: two buttons in `render_actions` next to **Comment**: **Approve** (`btn_primary`) and **Request changes** (`btn_secondary`, enabled only when `st.comment` is non-empty, hover text "Write the reasons in the comment box first"); both go through `st.confirm = Some(MrConfirm::Approve | RequestChanges)` and the existing `render_confirm` dialog (`style::confirm_dialog`); `mr_action` sends `submit_verdict` with `st.comment` as body and clears the comment on success; busy label "Submitting review…". Draft requests: Approve disabled with hover "Draft requests cannot be approved".

- [ ] **Step 1: Write the failing tests** (pure, in `github.rs` and `gitlab.rs` test modules):

```rust
#[test] fn github_review_body_events()
// review_body(Approve, "") == json!({"event":"APPROVE"}); review_body(RequestChanges, "fix x") == json!({"event":"REQUEST_CHANGES","body":"fix x"})
#[test] fn gitlab_request_changes_note_has_prefix()
// request_changes_note("fix x") starts with "**Changes requested**\n\n" and ends with "fix x"
#[test] fn verdict_labels()
// Verdict::Approve.label() == "Approve"; Verdict::RequestChanges.label() == "Request changes"
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib git::review::github && cargo test --lib git::review::gitlab`
Expected: compile error.

- [ ] **Step 3: Implement** the headless functions with `http::{client, send_text}` and the existing `with_headers`/`repo_path` helpers of each file, then the `MrConfirm` variants, `mr_action` arm and the buttons.

- [ ] **Step 4: Verify**

Run: `cargo test --lib git::review && cargo clippy --all-targets -- -D warnings`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/git/review/github.rs src/git/review/gitlab.rs src/git/review/mod.rs src/git/review/types.rs src/window_egui/git_jobs.rs src/window_egui/git_review_view.rs
git commit -m "feat(git-review): approve and request changes from the merge request tab

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```

---

### Task 9: Menu entry, docs, ADR

**Files:**
- Modify: `src/window_egui/app_menu.rs` (View menu item, palette description, handler)
- Modify: `docs/GIT_CLIENT.md` ("Merge Review" and "What is sent where")
- Create: `docs/adr/0014-merge-review-insights.md`
- Modify: `AGENTS.md` (Git client row: mention `review/{local,sql_in_diff,api_impact,insights}.rs`, worktrees under `<data dir>/review_worktrees/`)

**Interfaces:**
- Produces: palette key `"Git: Merge Requests Assigned to Me"` with menu label `"Merge Requests Assigned to Me"` under **View** (after "Harness History…"), description `"Open the Git sidebar with the pull and merge requests waiting for your review"`. Handler: `t.selected_menu = "Git".to_string(); for u in t.git.repo_ui.values_mut() { u.sub = GitSubMenu::Review; u.mrs_mine = true; } super::git_jobs::load_mrs(t, None);` (make `repo_ui`/`GitSubMenu` reachable; both are `pub` in `git_jobs.rs`).

- [ ] **Step 1: Add the menu item, description and handler**; run `cargo test --lib window_egui::app_menu` (existing tests check every `Item` has a description and a handler; add nothing else).

- [ ] **Step 2: Update `docs/GIT_CLIENT.md`** "Merge Review": after step 3 add **Review checks** (merge status from your local clone, schema changes and SQL findings against the cached schema of the project's connections, routes added/removed and the saved requests, integration test suites and business flows that cover them, warnings; Refresh checks; Check out branch creates `review/<number>`); rewrite step 4 (backend picker, what a CLI agent can read, read-only temporary checkout under the Tabular data folder, removed when the review ends); add step for **Approve / Request changes**; in "What is sent where" add: "Tabular's checks (merge status, schema changes, SQL findings, affected endpoints and tests) are added to the review prompt, redacted like the diff. Fetching the request into your clone only happens when *Fetch the request into the local clone* is on (Preferences > Git)."

- [ ] **Step 3: Write `docs/adr/0014-merge-review-insights.md`** in the style of ADR 0013 (Konteks, Keputusan 1–6 from the Spec section above, Konsekuensi: new settings fields with `serde(default)`, `review_worktrees/` folder, `git::review` now depends on `agent`, `dialect_for_type` moved).

- [ ] **Step 4: Verify everything**

Run: `cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test`
Expected: all clean and green (`perf_big_document` may fail under full-suite load; rerun alone per memory `perf-test-load-sensitive`).

- [ ] **Step 5: Commit**

```bash
git add src/window_egui/app_menu.rs docs/GIT_CLIENT.md docs/adr/0014-merge-review-insights.md AGENTS.md
git commit -m "docs+menu: Merge Review checks, backend picker and verdicts; ADR 0014

Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>"
```
