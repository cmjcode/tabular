# Access Guard (AccessFlow-style governance, part 1) — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give Tabular one governance layer, "Access Guard", that judges every write/DDL statement (editor, MCP agent, `tabular` CLI) with the same per-environment rules, lets a human unlock a blocked connection for a limited time with a written reason, and records every decision in a tamper-evident local audit log.

**Architecture:** A new headless module `src/guard/` (rules, policy store, time-boxed unlock, combined `assess`, audit log, blast-radius helper) sits on top of the existing `connection_safety::assess` and never weakens it. The three execution paths call `guard::assess` instead of `connection_safety::assess`; the MCP path gains the Safety-mode check it lacks today. One window, Tools > Access Guard, edits rules, shows unlocks and the audit log; the in-place surfaces (confirm dialog, new blocked dialog) stay where the user runs the query.

**Tech Stack:** Rust, eframe/egui, sqlx SQLite (`connections.db`, WAL, shared by the GUI and `tabular mcp`), `sha2` 0.11, `csv` 1.4, `chrono` 0.4 (all already in `Cargo.toml`; no new dependency).

**Spec:** No separate spec. The request: "bring the features of https://github.com/bablsoft/accessflow into Tabular; a Security tab (or a better name), or sub tabs under DB/API; analyse in depth how they should be applied". The analysis and the decisions it led to are below; they are the spec for this plan.

### How AccessFlow maps onto Tabular

AccessFlow is a server-side proxy: users never hold database credentials, so its controls are an enforcement boundary. Tabular is a desktop client that holds the credentials. Anything Tabular enforces stops mistakes and agents, not a determined user with `psql`. So the features worth porting are the ones that are useful as guardrails and evidence, and the ones that need a credential-less proxy or an identity provider are not.

| AccessFlow feature | In Tabular today | Decision |
|---|---|---|
| Deterministic SQL review rules, severity `OFF`/`WARN`/`BLOCK` per environment, protected tables | `connection_safety::assess` (3 fixed modes), `safety_guard`, `agent::access::is_destructive` | **This plan.** Rules with per-environment severity on top of Safety mode |
| Review queue and approval | Agent approval queue (`agent_approvals`) and modal; nothing for humans; MCP ignores Safety mode | **This plan** closes the MCP gap. Team (second person) approval is plan 3 |
| Break-glass and JIT grants | None | **This plan** as "Unlock": time-boxed, reason required, audited, humans only |
| Hash-chained audit log, CSV export | `agent_activity` (digest only, 90 days), `query_history` (text only, 150 rows per connection), no actor, no verdict | **This plan.** `guard_audit` table, SHA-256 chain |
| Pre-flight affected-row count | None | **This plan** for agent and CLI approvals. Editor dialog is plan 2 |
| Data classification tags, dynamic masking, sensitive-data discovery, export governance | None (grid, copy, export, MCP results and AI context all show raw values) | **Plan 2 "Sensitive Data"**: tags per column, masking in grid/copy/export/`AgentQueryResult`/AI context, local regex scanner |
| Multi-stage review plans, reviewer roles, self-approval ban, delegation, shared policy | Teams with roles `owner`/`admin`/`member` on tabular-server; no approvals or audit there | **Plan 3 "Team Review"**: policy inside `SharedProject`, approval requests through tabular-server |
| API governance (REST/SOAP/GraphQL/gRPC) | HTTP API workspace, no rules | **Plan 4**: same rules and audit for non-GET requests against Production environments |
| Routing policies, external decision hook, policy simulator, AI risk score | Lints, AI assistant | Later, after plan 3. A simulator over `guard_audit` becomes cheap once the log exists |
| SSO/SAML/SCIM, multi-tenancy, service accounts, SIEM streaming, Slack/PagerDuty/Jira, deployment gate, schema-change promotion, data lifecycle, recertification campaigns | — | **Not ported.** They need a server product, not a desktop client |

### Decisions

1. **Name: "Access Guard".** "Security" is too broad and Tabular already has Safety mode, Agent Access and Secrets. Safety mode stays as the coarse per-connection switch; Access Guard is the layer of rules, unlocks and audit around it.
2. **Placement: one window (Tools > Access Guard…), not a fifth sidebar tab and not sub tabs under DBs/APIs.** The sidebar tabs (DBs, APIs, Git, Team) are navigators of objects; governance is a cross-cutting policy that applies to DB, API and agent paths alike, and the audit table needs width. Splitting it into a DB sub tab and an API sub tab would duplicate the rule editor and audit view. The parts the user meets while working stay in place: the confirm dialog, a new "Blocked by Access Guard" dialog, and the existing connection Safety submenu. Tabs in the window: **Rules**, **Unlocks**, **Audit**. Plans 2 and 3 add **Sensitive Data** and **Reviews** to the same window.
3. **Rules never weaken today's behaviour.** `connection_safety::assess` is unchanged and still runs first. Each rule has a floor severity equal to what Tabular does today, and the default policy equals the floor, so an untouched install behaves exactly as before.
4. **Severity mapping:** `Warn` → `Verdict::Confirm` (human confirms; agent needs approval). `Block` → `Verdict::Block` (refused). An active unlock turns `Block` into `Confirm` for the human in the GUI only. Agents and the CLI never benefit from an unlock.
5. **Policy is local per machine** in `connections.db`, like `connection_safety` and `connection_environment`. Sharing it with a team is plan 3.
6. **Audit scope:** every statement that is not a pure read, plus every blocked, denied or cancelled attempt, from all three sources. Reads are not audited (they are in `query_history`). SQL text is stored after `agent::knowledge::redact_sql_secrets`, capped at 4,000 chars; the digest is of the original text.
7. **Tamper evidence is a plain SHA-256 chain**, not HMAC: a key stored on the same machine adds nothing. The docs must say the chain detects edits and deletions in the middle of the log, not a full rewrite by someone with file access.
8. **Actor** is the OS user name in this plan. Team identity comes with plan 3.
9. **Out of scope here, written down so nobody assumes otherwise:** grid cell edits, restore, transfer and drop-database keep their current `SafetyMode::ReadOnly` checks and are not judged by rules or audited yet (plan 2 picks them up together with masking, which touches the same files).

## Global Constraints

- Code comments and doc comments in Bahasa Indonesia; UI strings and docs in English (`tests/ui_english_strings.rs`).
- Icons only through `egui_icons::icons::ICON_*`; no emoji or raw Unicode glyphs (`tests/ui_glyph_coverage.rs`).
- `src/guard/` is headless: no `Tabular`, no egui, no dependency on `window_egui`. `src/agent/` must not depend on `window_egui` either.
- No database or network call from a render path. The GUI reads policy and unlocks from an in-memory cache and writes through `runtime::spawn`.
- A failed save is never reported as success: GUI saves show `toasts.error`; headless code uses `persist_notice::report`.
- No `unwrap()` on I/O paths. Errors as `thiserror` enums. Logging with the tag `[GUARD]`.
- Statement splitting through `agent::classify::classify_query` (which uses the project splitter); identifier quoting through `schema_objects::sql::{quote_ident, quote_qualified}`.
- No new crate. No second SQLite. No `Runtime::new`.
- The GUI and `tabular mcp` write `connections.db` at the same time; every multi-step write in `src/guard/` runs in one transaction.
- Gates: `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features collab -- -D warnings`, `cargo fmt --all --check`, `cargo test -j 4`. Format touched files with `rustfmt <file>`, not `cargo fmt -- <file>`.
- New user-facing feature gets a menu bar entry and a `PALETTE_COMMANDS` entry.

## Review Focus

1. **GUI and `tabular mcp` append to the audit log at the same moment.** The chain must stay intact, no row may share a `prev_hash`. Test `concurrent_appends_keep_chain_intact` (Task 5).
2. **Dangerous text hidden in or by comments and strings.** `DELETE FROM t -- WHERE id = 1` must be flagged; `UPDATE t SET a = 1 WHERE note = '1=1'` must not be flagged as always-true. Tests `comment_does_not_count_as_where`, `string_literal_is_not_always_true` (Task 1).
3. **The system clock moves backwards while an unlock is active.** The unlock must not last longer than granted. Test `clock_before_grant_is_not_active` (Task 3).
4. **`connections.db` written by a newer Tabular holds a rule or severity key this build does not know.** The row is skipped, the default applies, loading does not fail. Test `unknown_keys_are_skipped` (Task 2).
5. **Audit export opened in a spreadsheet when the SQL starts with `=` or contains newlines and quotes.** Cells are quoted and formula-neutralized. Test `csv_neutralizes_formulas` (Task 5).

---

### Task 1: Rules (`src/guard/rules.rs`)

**Files:**
- Create: `src/guard/mod.rs` (only `pub mod rules;` in this task), `src/guard/rules.rs`
- Modify: `src/lib.rs` (add `pub mod guard;`)

**Interfaces:**
- Consumes: `agent::classify::{classify_query, StatementKind}`, `safety_guard::analyze_safety(sql) -> Option<UnsafeDmlReport>` (`statement_type` is `"UPDATE"` or `"DELETE"`), `agent::access::is_destructive(&str) -> bool`, `models::enums::DatabaseType`.
- Produces:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity { Off, Warn, Block }          // key(): "off" | "warn" | "block"; parse(&str) -> Option<Self>; label()

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleId {
    UpdateWithoutWhere,   // AG001  floor Warn
    DeleteWithoutWhere,   // AG002  floor Warn
    AlwaysTrueWhere,      // AG003  floor Off
    Truncate,             // AG004  floor Warn
    DropObject,           // AG005  floor Warn   DROP DATABASE/SCHEMA/TABLE/USER/ROLE
    AlterDrop,            // AG006  floor Warn   ALTER TABLE ... DROP
    AnyDdl,               // AG007  floor Off    any statement classified Ddl
    PrivilegeChange,      // AG008  floor Off    GRANT / REVOKE
    ProtectedTable,       // AG009  floor Off    write or DDL naming a protected table
}
impl RuleId {
    pub const ALL: [RuleId; 9];
    pub fn id(self) -> &'static str;            // "AG001" ...
    pub fn parse(id: &str) -> Option<Self>;
    pub fn title(self) -> &'static str;         // English, e.g. "UPDATE without WHERE"
    pub fn description(self) -> &'static str;   // one English sentence
    pub fn floor(self) -> Severity;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit { pub rule: RuleId, pub statement: String, pub detail: String }

/// `protected`: pola glob (`*` saja), tidak peka huruf besar/kecil.
pub fn evaluate(db: &DatabaseType, sql: &str, protected: &[String]) -> Vec<Hit>;
pub fn glob_match(pattern: &str, name: &str) -> bool;
```

Behaviour the tests do not fully pin:
- Only MySQL, PostgreSQL, SQLite and MsSQL are evaluated; every other `DatabaseType` returns an empty list (the base verdict from `connection_safety` still applies to them).
- All checks run on the statement with comments and string literals blanked out, per statement from `classify_query`.
- `AlwaysTrueWhere` applies to UPDATE and DELETE: the top-level WHERE predicate, normalized (lowercase, no whitespace), is `true`, or `<literal>=<same literal>`, or contains a top-level `or true` / `or <literal>=<same literal>`.
- `ProtectedTable` applies to statements of kind `Write` or `Ddl`: any identifier token (last part of a qualified name, quotes removed) matches a pattern. This over-matches on purpose (a column with the same name triggers it); say so in the doc comment.
- `detail` is one English sentence naming the table when known, e.g. `"DELETE without WHERE on orders"`.

- [ ] **Step 1: Write the failing tests** in `src/guard/rules.rs` under `#[cfg(test)]`

```rust
fn ids(sql: &str) -> Vec<&'static str> {
    evaluate(&DatabaseType::PostgreSQL, sql, &["audit_*".to_string(), "users".to_string()])
        .iter().map(|h| h.rule.id()).collect()
}
#[test] fn update_and_delete_without_where() {
    assert_eq!(ids("UPDATE orders SET a = 1"), ["AG001"]);
    assert_eq!(ids("DELETE FROM orders"), ["AG002"]);
    assert!(ids("DELETE FROM orders WHERE id = 1").is_empty());
}
#[test] fn comment_does_not_count_as_where() {
    assert_eq!(ids("DELETE FROM orders -- WHERE id = 1"), ["AG002"]);
    assert_eq!(ids("DELETE FROM orders /* WHERE id = 1 */"), ["AG002"]);
}
#[test] fn always_true_where() {
    assert_eq!(ids("DELETE FROM orders WHERE 1=1"), ["AG003"]);
    assert_eq!(ids("UPDATE orders SET a = 1 WHERE id = 5 OR 1 = 1"), ["AG003"]);
    assert_eq!(ids("DELETE FROM orders WHERE TRUE"), ["AG003"]);
}
#[test] fn string_literal_is_not_always_true() {
    assert!(ids("UPDATE orders SET a = 1 WHERE note = '1=1'").is_empty());
}
#[test] fn ddl_rules() {
    assert_eq!(ids("TRUNCATE TABLE orders"), ["AG004"]);
    assert_eq!(ids("DROP TABLE orders"), ["AG005", "AG007"]);
    assert_eq!(ids("ALTER TABLE orders DROP COLUMN a"), ["AG006", "AG007"]);
    assert_eq!(ids("CREATE INDEX i ON orders (a)"), ["AG007"]);
    assert_eq!(ids("GRANT SELECT ON orders TO bob"), ["AG007", "AG008"]);
}
#[test] fn protected_tables() {
    assert_eq!(ids("UPDATE public.\"Users\" SET a = 1 WHERE id = 1"), ["AG009"]);
    assert_eq!(ids("INSERT INTO audit_2026 VALUES (1)"), ["AG009"]);
    assert!(ids("SELECT * FROM users").is_empty());
}
#[test] fn every_statement_is_checked() {
    assert_eq!(ids("SELECT 1; DELETE FROM orders"), ["AG002"]);
}
#[test] fn non_sql_engines_have_no_hits() {
    assert!(evaluate(&DatabaseType::Redis, "FLUSHALL", &[]).is_empty());
}
#[test] fn ids_round_trip() {
    for r in RuleId::ALL { assert_eq!(RuleId::parse(r.id()), Some(r)); }
}
```

Hits are ordered by statement, then by rule id.

- [ ] **Step 2: Run** `cargo test --lib guard::rules -j 4`. Expected: FAIL, `evaluate` not found.
- [ ] **Step 3: Implement** the types and `evaluate` in `src/guard/rules.rs`. `GRANT`/`REVOKE` classify as `Ddl`, which is why AG007 accompanies AG008.
- [ ] **Step 4: Run** `cargo test --lib guard::rules -j 4`. Expected: PASS.
- [ ] **Step 5: Commit**

```bash
rustfmt src/guard/mod.rs src/guard/rules.rs
git add src/lib.rs src/guard && git commit -m "feat(guard): aturan review SQL deterministik (AG001-AG009)"
```

### Task 2: Policy store (`src/guard/policy.rs`)

**Files:**
- Create: `src/guard/policy.rs`
- Modify: `src/guard/mod.rs` (`pub mod policy;`)

**Interfaces:**
- Consumes: `rules::{RuleId, Severity}`, `connection_env::Environment` (`key()`, `parse()`, `ALL`).
- Produces:

```rust
#[derive(Debug, Clone, Default)]
pub struct Policy {
    overrides: HashMap<(Option<Environment>, RuleId), Severity>,
    pub protected_tables: Vec<String>,
}
impl Policy {
    /// max(floor, override atau default).
    pub fn severity(&self, env: Option<Environment>, rule: RuleId) -> Severity;
    pub fn default_severity(env: Option<Environment>, rule: RuleId) -> Severity;  // = rule.floor() di semua environment
    pub fn is_overridden(&self, env: Option<Environment>, rule: RuleId) -> bool;
}
pub async fn load(pool: &SqlitePool) -> Result<Policy, sqlx::Error>;
/// `None` menghapus override (kembali ke default). Severity di bawah floor ditolak.
pub async fn set_severity(pool: &SqlitePool, env: Option<Environment>, rule: RuleId, severity: Option<Severity>) -> Result<(), PolicyError>;
pub async fn set_protected_tables(pool: &SqlitePool, patterns: &[String]) -> Result<(), PolicyError>;

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("{0} cannot be set below {1}")] BelowFloor(&'static str, &'static str),   // rule title, floor label
    #[error("pattern is empty or longer than 128 characters")] BadPattern,
    #[error(transparent)] Db(#[from] sqlx::Error),
}
```

Tables (created by a private `ensure_tables`, called by every public function):

```sql
CREATE TABLE IF NOT EXISTS guard_rule_severity (environment TEXT NOT NULL, rule TEXT NOT NULL, severity TEXT NOT NULL, PRIMARY KEY (environment, rule));
CREATE TABLE IF NOT EXISTS guard_protected_tables (pattern TEXT PRIMARY KEY);
```

`environment` holds `Environment::key()` or `"none"` for a connection with no environment. `set_protected_tables` trims, lowercases, de-duplicates and replaces the whole set in one transaction.

- [ ] **Step 1: Write the failing tests** (in-memory `SqlitePool`)

```rust
#[tokio::test] async fn defaults_equal_floor() {
    let p = load(&pool().await).await.unwrap();
    for r in RuleId::ALL { assert_eq!(p.severity(Some(Environment::Production), r), r.floor()); }
}
#[tokio::test] async fn override_is_per_environment() {
    let pool = pool().await;
    set_severity(&pool, Some(Environment::Production), RuleId::DeleteWithoutWhere, Some(Severity::Block)).await.unwrap();
    let p = load(&pool).await.unwrap();
    assert_eq!(p.severity(Some(Environment::Production), RuleId::DeleteWithoutWhere), Severity::Block);
    assert_eq!(p.severity(Some(Environment::Staging), RuleId::DeleteWithoutWhere), Severity::Warn);
    assert_eq!(p.severity(None, RuleId::DeleteWithoutWhere), Severity::Warn);
}
#[tokio::test] async fn below_floor_is_refused() {
    let r = set_severity(&pool().await, None, RuleId::Truncate, Some(Severity::Off)).await;
    assert!(matches!(r, Err(PolicyError::BelowFloor(..))));
}
#[tokio::test] async fn clearing_an_override_restores_default() { /* set Block, set None, expect floor and !is_overridden */ }
#[tokio::test] async fn unknown_keys_are_skipped() {
    let pool = pool().await; load(&pool).await.unwrap();
    sqlx::query("INSERT INTO guard_rule_severity VALUES ('production','AG999','block'),('moon','AG001','block'),('production','AG001','extreme'),('production','AG004','off')")
        .execute(&pool).await.unwrap();
    let p = load(&pool).await.unwrap();
    assert_eq!(p.severity(Some(Environment::Production), RuleId::UpdateWithoutWhere), Severity::Warn);
    assert_eq!(p.severity(Some(Environment::Production), RuleId::Truncate), Severity::Warn); // floor menang atas baris 'off'
}
#[tokio::test] async fn protected_tables_are_normalized() {
    let pool = pool().await;
    set_protected_tables(&pool, &[" Users ".into(), "users".into(), "audit_*".into()]).await.unwrap();
    assert_eq!(load(&pool).await.unwrap().protected_tables, ["audit_*", "users"]);
    assert!(matches!(set_protected_tables(&pool, &["  ".into()]).await, Err(PolicyError::BadPattern)));
}
```

- [ ] **Step 2: Run** `cargo test --lib guard::policy -j 4`. Expected: FAIL.
- [ ] **Step 3: Implement** `src/guard/policy.rs`. Skipped rows are logged once with `log::warn!("[GUARD] ...")`.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(guard): penyimpanan kebijakan per environment`.

### Task 3: Time-boxed unlock (`src/guard/elevation.rs`)

**Files:**
- Create: `src/guard/elevation.rs`
- Modify: `src/guard/mod.rs` (`pub mod elevation;`)

**Interfaces:**
- Produces:

```rust
pub const DURATIONS_MIN: [i64; 3] = [15, 30, 60];
pub const MIN_REASON_CHARS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elevation { pub connection_id: i64, pub reason: String, pub granted_at: i64, pub expires_at: i64 }  // detik unix
impl Elevation { pub fn is_active(&self, now: i64) -> bool; }   // granted_at <= now && now < expires_at

#[derive(Debug, thiserror::Error)]
pub enum ElevationError {
    #[error("give a reason of at least 10 characters")] ReasonTooShort,
    #[error("duration must be 15, 30 or 60 minutes")] BadDuration,
    #[error(transparent)] Db(#[from] sqlx::Error),
}
pub async fn grant(pool: &SqlitePool, connection_id: i64, reason: &str, minutes: i64, now: i64) -> Result<Elevation, ElevationError>;
pub async fn active(pool: &SqlitePool, connection_id: i64, now: i64) -> Result<Option<Elevation>, sqlx::Error>;
pub async fn list_active(pool: &SqlitePool, now: i64) -> Result<Vec<Elevation>, sqlx::Error>;
pub async fn revoke(pool: &SqlitePool, connection_id: i64) -> Result<bool, sqlx::Error>;
```

Table: `guard_elevation (connection_id INTEGER PRIMARY KEY, reason TEXT NOT NULL, granted_at INTEGER NOT NULL, expires_at INTEGER NOT NULL)`. `grant` replaces an existing row. `list_active` deletes rows that are no longer active. The reason is trimmed; its length is counted in `chars()`.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] async fn grant_then_expire() {
    let pool = pool().await;
    let e = grant(&pool, 7, "hotfix ticket OPS-12", 15, 1_000).await.unwrap();
    assert_eq!(e.expires_at, 1_000 + 900);
    assert!(active(&pool, 7, 1_899).await.unwrap().is_some());
    assert!(active(&pool, 7, 1_900).await.unwrap().is_none());
    assert!(active(&pool, 8, 1_001).await.unwrap().is_none());
}
#[tokio::test] async fn clock_before_grant_is_not_active() {
    let pool = pool().await;
    grant(&pool, 7, "hotfix ticket OPS-12", 60, 10_000).await.unwrap();
    assert!(active(&pool, 7, 9_000).await.unwrap().is_none());
}
#[tokio::test] async fn reason_and_duration_are_validated() {
    let pool = pool().await;
    assert!(matches!(grant(&pool, 7, "  fix  ", 15, 0).await, Err(ElevationError::ReasonTooShort)));
    assert!(matches!(grant(&pool, 7, "hotfix ticket OPS-12", 45, 0).await, Err(ElevationError::BadDuration)));
}
#[tokio::test] async fn revoke_and_list() { /* grant 7 and 8, revoke 7 -> true, list_active == [8]; revoke 7 again -> false */ }
```

- [ ] **Step 2: Run** `cargo test --lib guard::elevation -j 4`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(guard): unlock berbatas waktu dengan alasan`.

### Task 4: Combined assessment (`src/guard/mod.rs`)

**Files:**
- Modify: `src/guard/mod.rs`

**Interfaces:**
- Consumes: `connection_safety::{assess, effective, load_all, SafetyMode, Verdict}`, `connection_env::{effective, load_all, Environment}`, Tasks 1–2.
- Produces:

```rust
pub struct Context<'a> { pub mode: SafetyMode, pub env: Option<Environment>, pub policy: &'a policy::Policy, pub elevated: bool }

#[derive(Debug, Clone)]
pub struct Assessment {
    pub verdict: Verdict,
    pub hits: Vec<(rules::Hit, rules::Severity)>,   // hanya Warn dan Block
    pub unlock_used: bool,                          // Block diturunkan menjadi Confirm oleh unlock
}
impl Assessment { pub fn rule_ids(&self) -> String; }   // "AG002,AG009", urut, tanpa duplikat

pub fn assess(db: &DatabaseType, sql: &str, ctx: &Context<'_>) -> Assessment;

/// Mode, environment dan kebijakan untuk satu koneksi; dipakai jalur headless.
pub async fn load_for_connection(pool: &SqlitePool, connection_id: i64, connection_name: &str)
    -> Result<(SafetyMode, Option<Environment>, policy::Policy), sqlx::Error>;
```

Algorithm (the order matters and the tests alone do not fix the wording):

```text
base = connection_safety::assess(db, sql, ctx.mode)
hits = rules::evaluate(db, sql, &policy.protected_tables) with severity = policy.severity(ctx.env, rule), drop Off
strongest = Block if base is Block or any hit is Block; else Confirm if base is Confirm or any hit is Warn; else Allow
if strongest == Block and ctx.elevated:
    verdict = Confirm { title: "Unlocked: confirm to run", reason: <reasons> }, unlock_used = true
elif strongest == Block:
    verdict = Block { reason: <reasons> }
elif strongest == Confirm:
    verdict = Confirm { title: base title if base is Confirm else first hit's rule title, reason: <reasons> }
else Allow
<reasons> = base reason (if any) followed by each hit as "AG002 DELETE without WHERE on orders", joined with "; ", duplicates removed
```

- [ ] **Step 1: Write the failing tests**

```rust
fn ctx<'a>(mode: SafetyMode, env: Option<Environment>, p: &'a Policy, elevated: bool) -> Context<'a> { ... }
#[test] fn untouched_policy_matches_connection_safety() {
    let p = Policy::default();
    for sql in ["SELECT 1", "DELETE FROM t", "DROP TABLE t", "UPDATE t SET a=1 WHERE id=1", "INSERT INTO t VALUES (1)"] {
        for mode in SafetyMode::ALL {
            let a = assess(&DatabaseType::PostgreSQL, sql, &ctx(mode, Some(Environment::Production), &p, false));
            let b = connection_safety::assess(&DatabaseType::PostgreSQL, sql, mode);
            assert_eq!(std::mem::discriminant(&a.verdict), std::mem::discriminant(&b), "{sql} {mode:?}");
        }
    }
}
#[test] fn block_severity_blocks() { /* policy AG002=Block on Production: "DELETE FROM t" -> Block, reason contains "AG002"; on Staging -> Confirm */ }
#[test] fn second_statement_decides() { /* "SELECT 1; DELETE FROM t" with AG002=Block -> Block */ }
#[test] fn unlock_turns_block_into_confirm() {
    /* AG002=Block, elevated=true -> Confirm, title "Unlocked: confirm to run", unlock_used */
    /* SafetyMode::ReadOnly + "INSERT INTO t VALUES (1)" + elevated=true -> Confirm, unlock_used */
}
#[test] fn unlock_does_not_skip_confirmation() { /* elevated=true, Standard, "DELETE FROM t" -> Confirm, !unlock_used */ }
#[test] fn rule_ids_are_sorted_and_unique() { /* "DELETE FROM users; DELETE FROM users" with users protected at Warn -> "AG002,AG009" */ }
```

- [ ] **Step 2: Run** `cargo test --lib guard::tests -j 4`. Expected: FAIL.
- [ ] **Step 3: Implement** `assess` and `load_for_connection`.
- [ ] **Step 4: Run** `cargo test --lib guard:: -j 4`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(guard): penilaian gabungan Safety mode + aturan + unlock`.

### Task 5: Audit log (`src/guard/audit.rs`)

**Files:**
- Create: `src/guard/audit.rs`
- Modify: `src/guard/mod.rs` (`pub mod audit;`)

**Interfaces:**
- Consumes: `agent::knowledge::redact_sql_secrets(&str) -> String`, `agent::access::digest(&str) -> String`, `agent::classify::StatementKind`, `sha2::Sha256`, `csv`.
- Produces:

```rust
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const MAX_SQL_CHARS: usize = 4_000;
pub const RETENTION_DAYS: i64 = 365;
pub const MAX_ROWS: i64 = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum Source { Gui, Mcp, Cli }             // "gui" | "mcp" | "cli"
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum Outcome { Executed, Failed, Blocked, Denied, Cancelled }
                                                                                            // "executed" | "failed" | "blocked" | "denied" | "cancelled"
#[derive(Debug, Clone)]
pub struct AuditEvent {
    pub source: Source,
    pub actor: String,              // os_actor()
    pub client: String,             // nama klien MCP, "tabular-cli", atau "" untuk GUI
    pub connection_id: i64,
    pub connection_name: String,
    pub environment: String,        // Environment::key() atau ""
    pub database: String,
    pub kind: String,               // agent::access::kind_label
    pub sql: String,                // teks asli; append() yang meredaksi dan memotong
    pub verdict: String,            // "allow" | "confirm" | "block" | "unlock"
    pub rules: String,              // Assessment::rule_ids()
    pub outcome: Outcome,
    pub detail: String,             // mis. "3 rows affected", alasan blokir, alasan unlock; dipotong 500 char
}
#[derive(Debug, Clone)] pub struct AuditRow { pub id: i64, pub at: String, pub event: AuditEvent, pub digest: String, pub prev_hash: String, pub hash: String }
#[derive(Debug, Clone, Default)] pub struct AuditFilter { pub connection_id: Option<i64>, pub outcome: Option<Outcome>, pub search: String, pub days: Option<i64> }
#[derive(Debug, Clone, PartialEq, Eq)] pub enum ChainStatus { Intact { rows: i64 }, Broken { first_bad_id: i64 } }

pub fn os_actor() -> String;                                             // $USER, lalu $USERNAME, lalu "unknown"
pub fn should_record(kind: StatementKind, outcome: Outcome) -> bool;     // false hanya untuk Read + Executed/Failed
pub async fn append(pool: &SqlitePool, event: &AuditEvent) -> Result<i64, sqlx::Error>;
pub async fn list(pool: &SqlitePool, filter: &AuditFilter, limit: i64) -> Result<Vec<AuditRow>, sqlx::Error>;   // terbaru dulu
pub async fn verify(pool: &SqlitePool) -> Result<ChainStatus, sqlx::Error>;
pub async fn prune(pool: &SqlitePool, now: chrono::DateTime<chrono::Utc>) -> Result<u64, sqlx::Error>;
pub fn to_csv(rows: &[AuditRow]) -> String;
```

Table:

```sql
CREATE TABLE IF NOT EXISTS guard_audit (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at TEXT NOT NULL, source TEXT NOT NULL, actor TEXT NOT NULL, client TEXT NOT NULL DEFAULT '',
  connection_id INTEGER NOT NULL, connection_name TEXT NOT NULL, environment TEXT NOT NULL DEFAULT '', database_name TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL, statement_digest TEXT NOT NULL, statement TEXT NOT NULL, verdict TEXT NOT NULL, rules TEXT NOT NULL DEFAULT '',
  outcome TEXT NOT NULL, detail TEXT NOT NULL DEFAULT '', prev_hash TEXT NOT NULL, hash TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_guard_audit_at ON guard_audit (at);
```

Chain: `hash = sha256_hex(prev_hash + 0x1F + at + 0x1F + source + ... )` over the stored columns in table order from `at` to `detail`, joined with the unit separator `0x1F`. `at` is RFC 3339 UTC with seconds. `append` runs in one `BEGIN IMMEDIATE` transaction: read the newest row's `hash` (or `GENESIS`), compute, insert. `verify` walks rows by `id`; the oldest retained row's `prev_hash` is accepted as the anchor (pruning removes the head), every later row must link to its predecessor and hash to its own content. `prune` deletes rows older than `RETENTION_DAYS` and the oldest rows beyond `MAX_ROWS`. `to_csv` uses the `csv` writer with a header row (`at,source,actor,client,connection,environment,database,kind,verdict,rules,outcome,detail,statement,digest,hash`) and prefixes `'` to any cell that starts with `=`, `+`, `-`, `@`, tab or carriage return.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] async fn append_links_rows() {
    /* two appends -> row1.prev_hash == GENESIS, row2.prev_hash == row1.hash, verify == Intact { rows: 2 } */
}
#[tokio::test] async fn edit_and_delete_are_detected() {
    /* 3 appends; UPDATE guard_audit SET detail='x' WHERE id=2 -> Broken { first_bad_id: 2 } */
    /* fresh log, 3 appends; DELETE id=2 -> Broken { first_bad_id: 3 } */
}
#[tokio::test] async fn prune_keeps_chain_verifiable() {
    /* insert 3 rows with at = now-400d, now-10d, now; prune(now) == 1; verify == Intact { rows: 2 } */
}
#[tokio::test] async fn sql_is_redacted_and_capped() {
    /* sql "ALTER USER bob PASSWORD 'hunter2'" -> stored statement does not contain "hunter2"; digest == access::digest(original) */
    /* sql of 10_000 'x' -> stored statement has MAX_SQL_CHARS chars */
}
#[tokio::test] async fn concurrent_appends_keep_chain_intact() {
    /* file-backed SQLite in a fresh dir under std::env::temp_dir(), WAL, two separate pools (max 1 connection each);
       spawn 2 tasks x 50 appends; verify == Intact { rows: 100 }; SELECT COUNT(DISTINCT prev_hash) == 100 */
}
#[test] fn csv_neutralizes_formulas() {
    /* row with statement "=cmd|' /C calc'!A0" and detail "line1\n\"q\"" -> the statement cell starts with "'=",
       and csv::Reader parses the output back to exactly 1 record with 15 fields */
}
#[test] fn should_record_skips_plain_reads() {
    assert!(!should_record(StatementKind::Read, Outcome::Executed));
    assert!(should_record(StatementKind::Read, Outcome::Blocked));
    assert!(should_record(StatementKind::Write, Outcome::Executed));
    assert!(should_record(StatementKind::Unknown, Outcome::Failed));
}
#[tokio::test] async fn filter_by_outcome_search_and_days() { /* list() honours each AuditFilter field; search matches statement, connection_name and rules, case-insensitive */ }
```

- [ ] **Step 2: Run** `cargo test --lib guard::audit -j 4`. Expected: FAIL.
- [ ] **Step 3: Implement.** A busy database on `BEGIN IMMEDIATE` is retried up to 5 times with 50 ms pauses before returning the error.
- [ ] **Step 4: Run.** Expected: PASS (run `concurrent_appends_keep_chain_intact` three times in a row).
- [ ] **Step 5: Commit** `feat(guard): audit log berantai hash dengan ekspor CSV`.

### Task 6: Blast radius (`src/guard/preflight.rs`)

**Files:**
- Create: `src/guard/preflight.rs`
- Modify: `src/guard/mod.rs` (`pub mod preflight;`), `src/agent/ops.rs` (new method)

**Interfaces:**
- Consumes: `HeadlessSession::run_query(&self, id: i64, sql: &str, database: Option<&str>, max_rows: Option<usize>) -> Result<AgentQueryResult, AgentError>`, `WritePlan { connection_id, database, statements: Vec<PlannedStatement>, .. }`.
- Produces:

```rust
/// Query hitung yang tidak mengubah apa pun untuk satu UPDATE/DELETE satu-tabel; `None` bila bentuknya tidak didukung.
pub fn count_query(db: &DatabaseType, statement: &str) -> Option<String>;

impl HeadlessSession {
    /// Jumlah baris yang cocok untuk tiap UPDATE/DELETE di rencana; `None` bila ada yang tidak bisa dihitung
    /// atau melewati 3 detik. Tidak pernah menggagalkan pemanggil.
    pub async fn blast_radius(&self, plan: &WritePlan) -> Option<u64>;
}
```

`count_query` returns `None` for: engines other than MySQL/PostgreSQL/SQLite/MsSQL, anything that is not UPDATE or DELETE, a leading `WITH`, a join or comma in the target, PostgreSQL `UPDATE … FROM` / `DELETE … USING`, MsSQL `UPDATE alias … FROM`, `ORDER BY`/`LIMIT`/`TOP` on the statement. A trailing `RETURNING …` / `OUTPUT …` clause is dropped. The table name and the predicate are copied verbatim from the statement (no re-quoting).

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn simple_shapes() {
    let pg = DatabaseType::PostgreSQL;
    assert_eq!(count_query(&pg, "DELETE FROM public.orders WHERE status = 'x; y'").as_deref(),
               Some("SELECT COUNT(*) FROM public.orders WHERE status = 'x; y'"));
    assert_eq!(count_query(&pg, "UPDATE orders SET a = 1, b = 'WHERE' WHERE id > 5 RETURNING id").as_deref(),
               Some("SELECT COUNT(*) FROM orders WHERE id > 5"));
    assert_eq!(count_query(&pg, "delete from orders").as_deref(), Some("SELECT COUNT(*) FROM orders"));
}
#[test] fn unsupported_shapes() {
    let pg = DatabaseType::PostgreSQL;
    for sql in ["UPDATE a SET x = 1 FROM b WHERE a.id = b.id", "DELETE FROM a USING b WHERE a.id = b.id",
                "WITH c AS (SELECT 1) DELETE FROM a WHERE id IN (SELECT * FROM c)", "INSERT INTO a VALUES (1)", "TRUNCATE a"] {
        assert_eq!(count_query(&pg, sql), None, "{sql}");
    }
    assert_eq!(count_query(&DatabaseType::MySQL, "DELETE FROM a WHERE x = 1 LIMIT 10"), None);
    assert_eq!(count_query(&DatabaseType::Redis, "DEL k"), None);
}
#[test] fn generated_query_is_read_only() {
    let q = count_query(&DatabaseType::PostgreSQL, "DELETE FROM a WHERE id = 1").unwrap();
    assert!(crate::agent::classify::is_read_only(&DatabaseType::PostgreSQL, &q));
}
```

In `src/agent/ops.rs` tests (SQLite in-memory connection fixture already used there):

```rust
#[tokio::test] async fn blast_radius_counts_matching_rows() {
    /* table t with 5 rows, 3 of them status='old'; plan for "DELETE FROM t WHERE status='old'" -> Some(3); t still has 5 rows */
    /* plan for "DELETE FROM t WHERE status='old'; UPDATE t SET status='x'" -> Some(8) */
    /* plan containing "TRUNCATE t" only -> None */
}
```

- [ ] **Step 2: Run** `cargo test --lib guard::preflight -j 4 && cargo test --lib agent::ops -j 4`. Expected: FAIL.
- [ ] **Step 3: Implement.** `blast_radius` wraps each count in `tokio::time::timeout(Duration::from_secs(3), …)` and reads the first cell of the first row.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(guard): hitung baris terdampak sebelum UPDATE/DELETE`.

### Task 7: Agent and CLI enforcement

**Files:**
- Modify: `src/agent/ops.rs:261-328` (`plan_statement`), `src/agent/mcp.rs` (`run_write` at 1165, `obtain_approval` near 1015), `src/agent/query_cli.rs:568-625` (gates and audit), `docs/MCP.md`

**Interfaces:**
- Consumes: `guard::{assess, load_for_connection, Context}`, `guard::audit::{append, AuditEvent, Source, Outcome, os_actor, should_record}`, `HeadlessSession::blast_radius`, `access::{Decision, decide, kind_label}`.
- Produces: `WritePlan` gains `pub rules: String` (from `Assessment::rule_ids()`, serialized, empty when none) and `pub environment: String`. No signature changes.

Behaviour:
- `plan_statement`, after the per-statement loop: `load_for_connection`, then `guard::assess` with `elevated: false`. `Verdict::Block { reason }` pushes `Decision::Deny(reason)`. `Verdict::Confirm { reason, .. }` pushes `Decision::NeedsApproval(reason)`. `aggregate` already picks the strongest. If `load_for_connection` fails, the plan is `Deny("cannot read Access Guard policy")` (fail closed).
- This closes the gap that MCP `execute_statement` ignored the connection Safety mode. `query_cli.rs` "Gerbang 2" (lines 577–593) is deleted, because the same check now happens inside `plan_statement`.
- Before queueing an approval (`obtain_approval` in `mcp.rs`, `wait_for_approval` in `query_cli.rs`), call `session.blast_radius(&plan)` and, on `Some(n)`, append ` (about {n} rows match)` to the reason shown to the user.
- Audit: in `run_write` and in the CLI, one `audit::append` per attempt when `should_record(plan.strongest_kind(), outcome)`: refused → `Denied`, approval denied or expired → `Denied`, run ok → `Executed` with detail `"{n} rows affected"`, run error → `Failed`. `source` is `Mcp` or `Cli`, `client` is the MCP client name or `"tabular-cli"`. An `append` error is logged (`[GUARD]`) and reported with `persist_notice::report("guard_audit", Level::Error, "Access Guard could not write the audit log")`; it does not change the tool result.

- [ ] **Step 1: Write the failing tests** in `src/agent/ops.rs` tests (fixture: in-memory cache pool with one SQLite connection at `AccessLevel::Agent`)

```rust
#[tokio::test] async fn read_only_safety_mode_denies_agent_write() {
    /* connection_safety::set(pool, id, Some(SafetyMode::ReadOnly)); plan "INSERT INTO t VALUES (1)" -> Decision::Deny(_) */
}
#[tokio::test] async fn block_rule_denies_agent_even_when_unlocked() {
    /* policy AG002=Block for None env; elevation::grant(pool, id, "hotfix ticket OPS-12", 60, now);
       plan "DELETE FROM t" -> Decision::Deny(reason) with reason containing "AG002"; plan.rules == "AG002" */
}
#[tokio::test] async fn confirm_writes_mode_needs_approval() {
    /* SafetyMode::ConfirmWrites; plan "INSERT INTO t VALUES (1)" -> Decision::NeedsApproval(_) */
}
#[tokio::test] async fn plain_write_is_still_allowed() {
    /* defaults; plan "INSERT INTO t VALUES (1)" -> Decision::Allow, plan.rules == "" */
}
```

In `src/agent/query_cli.rs` tests, keep the existing read-only refusal test green and add:

```rust
#[tokio::test] async fn cli_write_is_audited() {
    /* run "INSERT INTO t VALUES (1)" through the CLI entry; audit::list(pool, &AuditFilter::default(), 10)
       has 1 row: source Cli, client "tabular-cli", outcome Executed, kind "write"; audit::verify == Intact { rows: 1 } */
}
#[tokio::test] async fn cli_refusal_is_audited() { /* ReadOnly mode, same statement -> 1 row with outcome Denied */ }
```

- [ ] **Step 2: Run** `cargo test --lib agent:: -j 4`. Expected: the new tests FAIL.
- [ ] **Step 3: Implement** the three edits. In `docs/MCP.md`, state that `execute_statement` now honours the connection Safety mode and Access Guard rules, and that a human unlock never applies to agents.
- [ ] **Step 4: Run** `cargo test --lib agent:: -j 4`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(agent): MCP dan CLI lewat Access Guard, dicatat di audit log`.

### Task 8: Editor enforcement and the blocked dialog

**Files:**
- Create: `src/window_egui/guard_state.rs`
- Modify: `src/window_egui/mod.rs` (module, field `guard: guard_state::GuardUiState`, fields beside `unsafe_dml_*` at 342–346), `src/window_egui/platform_ui.rs:378` (load at startup next to `connection_safety`), `src/editor.rs:10153-10232`, `src/dialog.rs` (new `render_guard_block_dialog`, cancel branch of `render_unsafe_dml_dialog` at 2965), `src/window_egui/app_impl.rs:5750` (render call), `src/window_egui/query_jobs.rs:43` (result hook)

**Interfaces:**
- Consumes: Tasks 2–5; `Tabular::connection_safety_mode(conn_id) -> SafetyMode`, `Tabular::connection_environment_by_id(conn_id) -> Option<Environment>`, `QueryResultMessage { query, connection_id, tab_id, .. }`, `style::ConfirmChoice`.
- Produces:

```rust
// src/window_egui/guard_state.rs
#[derive(Default)]
pub struct GuardUiState {
    pub policy: crate::guard::policy::Policy,
    pub unlocks: HashMap<i64, crate::guard::elevation::Elevation>,
    pub blocked: Option<BlockedQuery>,                 // dialog "Blocked by Access Guard" terbuka bila Some
    pub pending_audit: HashMap<usize, PendingAudit>,   // kunci: id tab
}
pub struct BlockedQuery { pub query: String, pub connection_id: i64, pub reason: String, pub unlock_reason: String, pub minutes: i64 }
pub struct PendingAudit { pub event: crate::guard::audit::AuditEvent }

impl Tabular {
    pub(crate) fn guard_is_unlocked(&self, conn_id: i64) -> bool;   // dari cache, dibanding waktu sekarang
    pub(crate) fn guard_reload(&mut self);                          // muat policy + unlock aktif lewat runtime, hasil masuk cache
    pub(crate) fn guard_audit(&self, event: crate::guard::audit::AuditEvent);   // append di background; gagal -> toasts.error sekali
}
// src/editor.rs
pub(crate) fn assess_query_for_active_tab(tabular: &window_egui::Tabular, query: &str) -> crate::guard::Assessment;   // tipe kembalian berubah
```

Behaviour:
- `assess_query_for_active_tab` builds `guard::Context` from the cache (`elevated: guard_is_unlocked(conn_id)`); with no connection it returns an `Assessment` with `Verdict::Allow`.
- `execute_query_with_safety`: `Confirm` opens the existing dialog as today. `Block` sets `guard.blocked` (instead of calling `block_query` directly), keeps the message-panel text, and audits `Outcome::Blocked`.
- `execute_query_bypass_checks`: still refuses on `Block`. When it proceeds, it stores a `PendingAudit` for the tab with verdict `"unlock"` if `unlock_used`, `"confirm"` if the assessment was `Confirm`, else `"allow"`, and `rules` from `rule_ids()`. Nothing is stored when `should_record(kind, Outcome::Executed)` is false. `kind` is the strongest `StatementKind` from `classify_query`.
- `query_jobs.rs:43`: when a result arrives for a tab with a `PendingAudit`, remove it and audit `Executed` (detail `"{n} rows affected"` when known) or `Failed` (detail = error text).
- Cancel in the confirm dialog audits `Outcome::Cancelled`.
- `render_guard_block_dialog(tabular, ctx)`: window titled `Blocked by Access Guard`, the reason text, the SQL (read-only, monospace via `.family()`), then an unlock row: a single-line reason field with hint `Why do you need this? (ticket, incident)`, a duration choice `15 min` / `30 min` / `60 min`, button `Unlock and review` (enabled when the trimmed reason has at least `MIN_REASON_CHARS` chars), and `Close`. `Unlock and review` calls `elevation::grant` in the background; on success it audits verdict `"unlock"`, outcome `Blocked`, detail `Unlocked for {n} min: {reason}`, updates the cache, closes the dialog and calls `execute_query_with_safety` again (which now shows the confirm dialog titled `Unlocked: confirm to run`). On failure: `toasts.error`, dialog stays open.
- Icons: `ICON_LOCK` / `ICON_LOCK_OPEN` if they exist in `egui_icons::icons` (grep first; otherwise the nearest existing lock icon).

- [ ] **Step 1: Write the failing tests** in `src/editor.rs` tests (use the existing `Tabular` test constructor used by other editor tests; set `guard.policy`/`guard.unlocks` directly)

```rust
#[test] fn block_rule_opens_blocked_dialog_and_does_not_run() {
    /* policy AG002=Block; active tab on a PostgreSQL connection; execute_query_with_safety("DELETE FROM t")
       -> t.guard.blocked.is_some(), !t.show_unsafe_dml_dialog, !t.query_execution_in_progress */
}
#[test] fn unlocked_connection_gets_confirm_instead_of_block() {
    /* same policy, guard.unlocks has an Elevation active now -> show_unsafe_dml_dialog, unsafe_dml_type == "Unlocked: confirm to run" */
}
#[test] fn expired_unlock_blocks_again() { /* Elevation with expires_at in the past -> guard.blocked.is_some() */ }
#[test] fn bypass_still_refuses_block() { /* execute_query_bypass_checks("DELETE FROM t") with AG002=Block, no unlock -> not in progress */ }
#[test] fn select_stores_no_pending_audit() { /* execute_query_bypass_checks("SELECT 1") -> guard.pending_audit.is_empty() */ }
```

- [ ] **Step 2: Run** `cargo test --lib editor:: -j 4`. Expected: the new tests FAIL to compile.
- [ ] **Step 3: Implement** `guard_state.rs`, the `editor.rs` changes, the dialog and the result hook. Update the other callers of `assess_query_for_active_tab` (grep) to read `.verdict`.
- [ ] **Step 4: Run** `cargo test --lib editor:: -j 4 && cargo test --test ui_english_strings --test ui_glyph_coverage -j 4`. Expected: PASS.
- [ ] **Step 5: Check in the app.** `cargo run`, on a scratch SQLite connection: `DELETE FROM t` shows the confirm dialog as before; after setting AG002 to Block via `sqlite3 connections.db "INSERT INTO guard_rule_severity VALUES ('none','AG002','block')"` and restarting, it shows the blocked dialog; unlocking with a reason leads to the confirm dialog and the statement runs. Use a scratch `HOME` and `TABULAR_DATA_DIR` so real data is not touched.
- [ ] **Step 6: Commit** `feat(guard): editor lewat Access Guard, dialog blokir dengan unlock`.

### Task 9: Access Guard window, menu entry, docs

**Files:**
- Create: `src/window_egui/access_guard_ui.rs`, `docs/ACCESS_GUARD.md`, `docs/adr/0014-access-guard.md`
- Modify: `src/window_egui/mod.rs` (`pub mod access_guard_ui;`), `src/window_egui/app_impl.rs:5803` (render call each frame), `src/window_egui/app_menu.rs` (`MENUS` Tools section, `PALETTE_COMMANDS`, `run_extra_command` at 444), `src/window_egui/sidebar_tree.rs:4917` (`render_safety_menu`), `AGENTS.md` (Layout row)

**Interfaces:**
- Consumes: Tasks 2, 3, 5 and 8; window pattern of `src/window_egui/data_health_ui.rs` (private `State` in egui temp memory, `Arc<Mutex<Option<T>>>` result slots, background threads); `style::render_segmented_nav`, `style::confirm_dialog`.
- Produces:

```rust
pub fn open(t: &mut Tabular, ctx: &egui::Context);
pub fn open_tab(t: &mut Tabular, ctx: &egui::Context, tab: GuardTab);
pub fn render(t: &mut Tabular, ctx: &egui::Context);
#[derive(Clone, Copy, PartialEq, Eq, Default)] pub enum GuardTab { #[default] Rules, Unlocks, Audit }
```

Menu: `Item("Access Guard…", "Tools: Access Guard", None)` placed directly after the Agent Access entry; palette description `Rules, unlocks and audit log for statements that change data`.

Window `Access Guard`, three tabs:
- **Rules.** An environment selector (`No environment`, then `Environment::ALL` labels). A row per `RuleId::ALL`: id, title, description, and a severity choice `Off` / `Warn` / `Block`, where choices below `floor()` are disabled with hover text `Tabular always asks before this statement`. A `Reset` link per overridden row. Below: `Protected tables`, one pattern per line, with `Save`. Every change calls `policy::set_*` in the background, then `guard_reload`; errors go to `toasts.error`.
- **Unlocks.** Active unlocks: connection name, reason, time left, `Revoke` button. Empty state: `No connection is unlocked.`
- **Audit.** Filters: connection, outcome, days (`7`, `30`, `90`, `All`), search box. A table (newest first, 500 rows): time, source, actor, connection with environment badge, kind, verdict, rules, outcome, statement (one line, full text on hover). Buttons `Verify chain` (shows `Log intact: {n} entries` or `Log altered at entry #{id}` in the error colour) and `Export CSV…` (file dialog, `#[cfg(not(target_os = "ios"))]`, writes `audit::to_csv` of the filtered rows; a write error is a `toasts.error`). Loading and verification run in background threads with a `Loading…` placeholder. `audit::prune` runs once when the window first opens in a session.

`render_safety_menu` gains two entries under the mode list: `Unlock…` (opens the blocked-dialog unlock row for that connection with an empty query; after granting, nothing runs) or `Lock now` when an unlock is active, and `Access Guard rules…` (calls `open_tab(.., GuardTab::Rules)`).

Docs:
- `docs/ACCESS_GUARD.md` (English): what Access Guard is and is not (a guardrail and an evidence log on this machine, not an enforcement boundary: someone with the credentials can use another client), the rule table (id, title, floor), severity meanings for humans and for agents, unlock rules (humans only, 15/30/60 min, reason of at least 10 characters), what the audit log records and does not record (no pure reads; grid edits, restore and transfer not yet), what `Verify chain` proves, the storage tables, and the roadmap (Sensitive Data, Team Review, API rules).
- `docs/adr/0014-access-guard.md` (Bahasa Indonesia, header `# ADR 0014: Access Guard, tata kelola akses ala AccessFlow di sisi klien`, `Tanggal: 2026-12-10 · Status: Diterima`, sections `## Konteks`, `## Keputusan`, `## Konsekuensi`): record decisions 1–9 from this plan's Spec section and the mapping table.
- `AGENTS.md`: one Layout row `| Access Guard | src/guard/ (headless: rules, policy, elevation, audit, preflight), src/window_egui/{guard_state,access_guard_ui}.rs | … see docs/ACCESS_GUARD.md, ADR 0014 |`, and in "Conventions" change "New SQL execution paths must respect `connection_safety::assess`" to name `guard::assess`.

- [ ] **Step 1: Write the failing test** in `src/window_egui/access_guard_ui.rs`

```rust
#[test] fn severity_choices_respect_floor() {
    assert_eq!(allowed_choices(RuleId::Truncate), [Severity::Warn, Severity::Block]);
    assert_eq!(allowed_choices(RuleId::AnyDdl), [Severity::Off, Severity::Warn, Severity::Block]);
}
#[test] fn time_left_label() {
    assert_eq!(time_left(1_000, 1_000 + 61), "2 min left");
    assert_eq!(time_left(1_000, 1_000 + 60), "1 min left");
    assert_eq!(time_left(1_000, 1_000), "expired");
}
```

(`fn allowed_choices(rule: RuleId) -> Vec<Severity>`, `fn time_left(now: i64, expires_at: i64) -> String`, both private to the module.)

- [ ] **Step 2: Run** `cargo test --lib window_egui::access_guard_ui -j 4`. Expected: FAIL.
- [ ] **Step 3: Implement** the window, the menu entry, the Safety submenu entries, and write the three docs.
- [ ] **Step 4: Run the gates**

```bash
cargo test --lib window_egui::access_guard_ui window_egui::app_menu -j 4
cargo test --test ui_english_strings --test ui_glyph_coverage -j 4
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --features collab -- -D warnings
cargo fmt --all --check
cargo test -j 4
```

Expected: all PASS (the menu test confirms `Tools: Access Guard` is in `PALETTE_COMMANDS`; `perf_big_document` may fail under full-suite load and passes alone).

- [ ] **Step 5: Check in the app** with a scratch `HOME` and `TABULAR_DATA_DIR`: open Tools > Access Guard, set AG002 to Block for `No environment`, run `DELETE FROM t` (blocked), unlock, confirm, run; the Audit tab shows a `blocked` row and an `executed` row with verdict `unlock`; `Verify chain` says intact; `Export CSV…` writes a file that opens with one header row. Take a screenshot and confirm every icon renders (no empty boxes).
- [ ] **Step 6: Commit** `feat(guard): jendela Access Guard (Rules, Unlocks, Audit), menu, dokumentasi, ADR 0014`.
