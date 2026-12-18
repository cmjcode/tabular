# Wave 6D: Security Audit, Wider Passive Checks (OSV Dependencies, Secrets in Git History, Entropy, SARIF, Headers and TLS, Dockerfile/Compose)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the passive gaps of the Security Audit without changing its read-only nature (ADR 0015):
- known-vulnerable dependencies from lockfiles (OSV), online by opt-in, with a defined offline behaviour;
- secrets in the git history, high-entropy strings and more token shapes;
- SARIF 2.1.0 output for code-scanning dashboards;
- HTML security headers (CSP, framing, Referrer-Policy) and TLS (legacy protocol, certificate validity and expiry);
- Dockerfile and docker-compose rules.

**Architecture:** Everything is a new fact collector plus fixed rules in `src/security_audit/`, following the existing split "facts → `check_*` → `Finding`" (`api.rs`, `code.rs`). New files: `deps.rs` (lockfile parsers), `osv.rs` (matching, online client with cache, offline database), `history.rs` (git log scanner), `iac.rs` (Dockerfile/compose), `tls.rs` (TLS facts), `sarif.rs` (renderer). `run.rs` gets new optional dependencies in `AuditDeps` so tests use fakes. New checks join `CODE_CHECKS`/`API_CHECKS`, so the report's Appendix A, the "Not checked" list, baselines and acceptance work unchanged.

**Tech Stack:** Rust 2024, `regex`, `serde_json`, `semver` 1.0 (range fallback), `zip` 9 (offline OSV archives), `reqwest` 0.13.5 (`ClientBuilder::tls_info`, `tls::TlsInfo::peer_certificate`, verified in the registry source), `chrono`, `repo_setup::yaml` (in-house YAML subset), `git` CLI. No new crate.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.6 item 5 ("Security: pemindaian dependensi lewat OSV; secret di riwayat git; SARIF; header dan TLS tambahan; aturan Dockerfile/compose"); gap table §2.6 rows 1, 3, 4, 5, 6. ADR 0015 "Konsekuensi" lists dependency scanning and git-history secrets as follow-ups.

## Findings this plan is based on (read 2026-12-18)

- Check registries: `DB_CHECKS` (19), `API_CHECKS` (13, `src/security_audit/api.rs:496-588`), `CODE_CHECKS` (11, `src/security_audit/code.rs:586-664`; test `assert_eq!(CODE_CHECKS.len(), 11)` at `code.rs:1204`). `report::build` lists them in Appendix A (`src/security_audit/report.rs:354-370`). `CheckInfo { id, title, category, reference, advice }` (`db_checks.rs:8`).
- `Category` has 10 variants (`model.rs:85-121`); no "vulnerable dependency" category. `Scope` is `Database | Api | Code` (`model.rs:57`); `AuditRun::rechecked` matches it exhaustively (`model.rs:257-286`).
- Secrets today: `SECRET_ASSIGN`, `SECRET_UNQUOTED`, six `TOKEN_SHAPES` (AWS, private key block, `ghp_`, Slack, Stripe live, Google API key; `code.rs:156-180`) and `DB_URL`. `redact_secrets` (`code.rs:315`) masks the same patterns, so a new shape must be added to both detection and redaction (it is, because both iterate `TOKEN_SHAPES`). Only files at HEAD are read (`scan_repo`, `code.rs:479`).
- Dependencies today: only `CODE-GOV-001` "manifest without lockfile" (`manifests_without_lock`, `code.rs:719`).
- Git helpers: `repo_scan::{tracked_files, head_commit, changed_files}` (`src/repo_scan.rs:645-700`) run through `run_git_output` (`:521`) → `git::cli::run` (`src/git/cli.rs:21`), which buffers the whole output. No streaming git helper exists.
- API facts: `ResponseFacts { status, headers (lowercase names, redacted), json_keys, error_signature, error }` (`api.rs:22`); probes are GET/HEAD only, at most `MAX_PROBES = 200` (`api.rs:15`), sent by `no_redirect_send` (`:459`, own `reqwest::Client`, 20 s timeout). Header checks today: HSTS, nosniff, version disclosure, CORS, cookies (`check_api`, `:664`).
- Production consent: without it `run_audit` calls `collect` with a sender that is never used (`run.rs:280-299`).
- Reports: `render_for_path` picks PDF/MD/JSON/HTML by extension (`report.rs:866-878`); the CLI writes each `--report` (`security_audit_cli.rs:205-209`); the UI export dialog offers PDF/MD/HTML/JSON (`security_audit_ui.rs:~1636-1665`).
- `AuditRun::incomplete` (`model.rs:246`) drives verdict "Incomplete" and CLI exit 1.
- Compose and YAML: `repo_setup::compose::{is_compose_file, parse, image_type}` (`src/repo_setup/compose.rs:12, 56, 108`), `repo_setup::yaml::parse` (`yaml.rs:109`).
- Lockfile constraints: `semver = "1.0"`, `zip = "9"` (deflate) are in `Cargo.toml`; no TOML crate, so `Cargo.lock`/`poetry.lock` are parsed line by line.

## Global Constraints

- Branch `roadmap/wave-6d-security-scanning` from `main`, worktree `.worktrees/wave-0`. Commit per task; merge to `main` at the end. Never `git stash`.
- Comments in Bahasa Indonesia; finding titles, evidence, advice, UI strings, CLI output and docs in English. Icons `ICON_*`.
- **Read-only stays true.** New network traffic is limited to: TLS handshakes to origins already probed (same Production consent, counted in `MAX_PROBES`) and, only when the user opts in, OSV lookups to `https://api.osv.dev`. Nothing is written to the audited systems.
- **OSV privacy:** the online lookup sends only `(ecosystem, package name, version)` triples. Never file paths, repository names, project names or hostnames. Requests carry a generic `User-Agent: tabular-audit`. Off by default (`AuditSetup::osv_online = false`; CLI `--osv`).
- **No secret reaches the saved run, the report, SARIF or the AI**: every excerpt goes through `redact_line`; history hits show commit, file and key name, never the value; entropy hits are redacted by the same function.
- Every new check has an ID, a reference (OWASP/CWE/CIS), an advice line, a row in `docs/SECURITY_AUDIT.md` and an entry in `CODE_CHECKS`/`API_CHECKS`.
- Caps are recorded in "Not checked", never silently dropped.
- CLI and MCP stay rules-only (ADR 0015 decision 7). MCP never sends OSV lookups (no way to get the user's consent): it runs with `osv_online = false` and an `--osv-db` path is not exposed.
- Gates per task: `cargo clippy --all-targets -- -D warnings`, `rustfmt --edition 2024 <changed files>`, the task's tests. Full gates at the end.

## Review Focus

1. **Offline or blocked network with `--osv`**: no hang beyond 20 s per batch; cached answers (≤ 7 days old) are used; packages without an answer are listed in "Not checked" with reason "OSV.dev not reachable"; the run is Incomplete and the CLI exits 1. Without `--osv`, the run lists "dependency vulnerability lookup is off" and is **not** Incomplete. Tests: `offline_uses_cache_then_reports_unchecked`, `lookup_off_is_not_incomplete` (Task 3).
2. **A secret removed from HEAD but present in history** is reported as `CODE-SEC-003` with the commit hash and key name and without its value; a secret still at HEAD is reported only once (as `CODE-SEC-001`). Test: `history_reports_removed_secret_once_without_value` (Task 5).
3. **Entropy false positives**: lockfile hashes, UUIDs, hex digests, base64 images in test fixtures and minified bundles are not reported as secrets. Test: `entropy_ignores_hashes_uuids_and_lockfiles` (Task 4).
4. **TLS probe against a server that does not speak TLS, closes the socket, or answers slowly**: the probe times out in 5 s and records "Not checked" for that origin; no finding is invented. Test: `legacy_probe_handles_non_tls_and_silence` (Task 8).
5. **SARIF consumers**: GitHub code scanning rejects files without `version`, `runs[].tool.driver.name` or with a result whose `ruleId` is not in `rules`; code findings must carry a relative `uri` and `startLine`; accepted findings must be suppressed, not dropped. Test: `sarif_is_valid_shape_and_suppresses_accepted` (Task 9).

---

### Task 1: Lockfile parsers

**Files:**
- Create: `src/security_audit/deps.rs`
- Modify: `src/security_audit/mod.rs` (`pub mod deps;`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
  pub enum Ecosystem { CratesIo, Npm, PyPI, Go, Packagist, RubyGems }
  impl Ecosystem { pub fn osv_name(self) -> &'static str; } // "crates.io","npm","PyPI","Go","Packagist","RubyGems"
  #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
  pub struct Package { pub ecosystem: Ecosystem, pub name: String, pub version: String, /// path relatif lockfile
      pub lockfile: String }
  pub const MAX_PACKAGES: usize = 20_000;
  pub fn is_lockfile(rel: &str) -> bool;
  /// `None` bila bukan lockfile yang dikenal. Paket unik per (ekosistem, nama, versi).
  pub fn parse_lockfile(rel: &str, text: &str) -> Option<Vec<Package>>;
  /// Semua lockfile ter-track (lewati `repo_scan::SKIP_DIRS`), dibaca dari disk.
  pub fn collect(root: &std::path::Path, tracked: &[String]) -> (Vec<Package>, Vec<Skipped>);
  ```
- Formats: `Cargo.lock` (`[[package]]` blocks, `name`/`version` lines; skip packages without `source` = workspace members); `package-lock.json` (v2/v3 `packages` keys `node_modules/<name>` incl. nested and scoped, v1 `dependencies` recursive; skip `link: true`); `yarn.lock` v1 (`"name@range", name@range:` headers + `  version "x"`) and Berry (`"name@npm:range":` + `  version: x`); `pnpm-lock.yaml` (`packages:` keys `/name@1.2.3`, `/name/1.2.3`, `name@1.2.3(peer)`; via `repo_setup::yaml`); `requirements*.txt` (only `name==version`, case-folded, extras stripped; other lines counted in a Skipped "N unpinned requirements not checked"); `poetry.lock` and `Pipfile.lock` (`default` + `develop`); `go.sum` (module + version, `/go.mod` suffix stripped, deduped); `composer.lock` (`packages` + `packages-dev`, leading `v` kept as given); `Gemfile.lock` (`specs:` entries `    name (version)`, platform suffix stripped).
- Over `MAX_PACKAGES` → truncated + Skipped. Unparsable lockfile → Skipped with the parser message.

- [ ] **Step 1: Write failing tests** with inline fixtures, one per format (`cargo_lock`, `npm_v1_and_v3`, `yarn_v1_and_berry`, `pnpm`, `requirements_pinned_only`, `poetry_and_pipfile`, `go_sum_dedup`, `composer`, `gemfile`): each asserts exact `(ecosystem, name, version)` sets, including a scoped npm package `@scope/pkg` and a `go.sum` pair with `/go.mod`.
- [ ] **Step 2:** `cargo test --lib security_audit::deps` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): parse lockfiles of Cargo, npm, yarn, pnpm, pip, poetry, Go, Composer and Bundler`.

### Task 2: OSV matching and offline database

**Files:**
- Create: `src/security_audit/osv.rs`
- Modify: `src/security_audit/mod.rs`, `src/security_audit/model.rs` (`Category::Dependencies`, label "Vulnerable dependencies")

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
  pub struct Vuln { pub id: String, pub aliases: Vec<String>, pub summary: String, pub severity: Severity, pub fixed: Vec<String> }
  #[derive(Debug, Clone, Default, PartialEq)]
  pub struct OsvAnswer {
      /// (indeks paket, kerentanan)
      pub found: Vec<(usize, Vuln)>,
      /// Indeks paket yang tidak bisa dicek.
      pub unchecked: Vec<usize>,
      /// Alasan untuk `unchecked`, mis. "OSV.dev not reachable".
      pub note: Option<String>,
      /// Jawaban dari cache: umur tertua dalam hari.
      pub cache_age_days: Option<u32>,
  }
  pub trait OsvSource: Sync { fn lookup(&self, pkgs: &[Package], cancel: &AtomicBool) -> OsvAnswer; }
  /// Severity dari rekaman OSV: `database_specific.severity` (GHSA LOW/MODERATE/HIGH/CRITICAL),
  /// id `MAL-` → Critical, selain itu Medium.
  pub fn severity_of(record: &serde_json::Value) -> Severity;
  /// Paket terkena: cocok `affected[].package` (nama dinormalisasi per ekosistem: PyPI lower-case
  /// dengan `-`/`_`/`.` disamakan) dan versi ada di `versions`, atau di dalam rentang
  /// `SEMVER`/`ECOSYSTEM` (introduced/fixed/last_affected) bila versinya semver yang valid.
  pub fn affects(record: &serde_json::Value, pkg: &Package) -> bool;
  pub fn vuln_from(record: &serde_json::Value) -> Vuln;
  /// Basis data OSV lokal: folder berisi `*.json` atau arsip ekosistem `all.zip`
  /// (dump resmi OSV per ekosistem). Indeks nama paket dibangun sekali per run.
  pub struct OfflineOsv { pub path: std::path::PathBuf }
  impl OsvSource for OfflineOsv { … }
  ```
- `affects` without a `versions` list and with a non-semver version (e.g. PyPI `2.0rc1`) → false, and the package index goes to `unchecked` with note "version not comparable offline" (only in `OfflineOsv`).

- [ ] **Step 1: Write failing tests** with small OSV JSON records (GHSA style with `versions`; one with only SEMVER ranges; one `MAL-`):
  - `matches_explicit_versions_and_semver_ranges`: `1.2.3` in range `introduced 1.0.0, fixed 1.2.4` → true; `1.2.4` → false; PyPI name `Django` vs record `django` → true.
  - `severity_mapping`.
  - `offline_db_from_dir_and_zip`: write two records to a temp dir and to a temp `all.zip` (via `zip` crate) → same answers.
- [ ] **Step 2:** `cargo test --lib security_audit::osv` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): OSV vulnerability matching and offline OSV database`.

### Task 3: Online OSV with cache, the CODE-DEP-001 rule, and offline behaviour

**Files:**
- Modify: `src/security_audit/osv.rs` (`OnlineOsv`)
- Modify: `src/security_audit/code.rs` (`CODE_CHECKS` + `check_dependencies`; count test `:1204`)
- Modify: `src/security_audit/run.rs` (`AuditRequest`, `AuditDeps`, stage 2 `:230-270`)
- Modify: `src/security_audit/model.rs` (`AuditSetup::osv_online: bool` default false; `AuditRun::incomplete` `:246`)
- Modify: `src/security_audit_cli.rs` (`--osv`, `--osv-db <path>`; `USAGE`)
- Modify: `src/agent/test_tools.rs` (`run_security_audit`, `:725`: `osv: None` explicitly)

**Interfaces:**
- `OnlineOsv { cache_dir: PathBuf }` (`store::audit_dir().join("osv_cache")`): POST `https://api.osv.dev/v1/querybatch` with ≤ 1,000 queries per call, then `GET /v1/vulns/{id}` per distinct id; client timeout 20 s, `User-Agent: tabular-audit`; requests through `crate::runtime::block_on` (the audit runs on a background thread). Cache: one JSON file per `ecosystem/name/version` (sanitized file name) holding the vuln ids and their records plus `fetched_at`; fresh hits (< 7 days) skip the network. On a network error: answer from cache of any age (set `cache_age_days`), remaining packages → `unchecked`, `note = "OSV.dev not reachable"`.
- `pub const OSV_UNREACHABLE: &str = "OSV.dev not reachable";`
- New check `CODE-DEP-001` "Dependency with a known vulnerability", `Category::Dependencies`, reference "OWASP A06:2021 Vulnerable and Outdated Components; CWE-1395", advice "Upgrade to a fixed version (listed in the evidence) or replace the package; if the vulnerable code path is not used, accept the finding with a reason." One finding per vulnerable package: target `"<repo> / <lockfile> # <name>@<version>"`, fingerprint `code_fingerprint("CODE-DEP-001", repo, lockfile, "name@version", 0)`, severity = highest vuln severity, evidence `"GHSA-…/CVE-… (High): <summary, 120 chars>; fixed in 1.2.4"` for up to 5 vulns plus "and N more". Packages in a test-only lockfile path are still reported (lockfiles are production inputs). `MAX_HITS_PER_CHECK` applies.
- `AuditDeps::osv: Option<&'a dyn OsvSource>`; `AuditRequest::osv_online: bool` (for the "Scope and method" text). Stage 2 for each repo with `tracked` → `deps::collect` → lookup → `check_dependencies`. When `deps.osv` is `None`: one Skipped `{check: "CODE-DEP-001", target: repo, reason: "dependency vulnerability lookup is off (use --osv or --osv-db, or turn it on in the audit setup)"}`. `unchecked` → Skipped `{check: "CODE-DEP-001", target: repo, reason: "<note>: N packages not checked"}`. `incomplete()` also returns true when a Skipped has `check == "CODE-DEP-001"` and its reason starts with `OSV_UNREACHABLE`.
- `report.rs`: add a `METHOD_DEPS` sentence to "Scope and method" when the lookup ran ("Dependencies were checked against the OSV database (online|offline); only package names and versions were sent.").

- [ ] **Step 1: Write failing tests**:
  - `run.rs` tests with a fake `OsvSource`: `dep_findings_from_fake_osv` (one vulnerable package → one `CODE-DEP-001` High finding with the fixed version in evidence); `lookup_off_is_not_incomplete`; `offline_uses_cache_then_reports_unchecked` (fake answers 2 of 3 from "cache" and 1 unchecked with `OSV_UNREACHABLE` → run incomplete, Skipped mentions "1 packages").
  - `osv.rs`: `online_request_body_has_only_name_version_ecosystem` (serialize the batch body for a package whose lockfile path is `secret-project/app/package-lock.json` → JSON lacks `secret-project`).
  - `code.rs`: the registry count test becomes 12 for now (later tasks raise it).
  - `security_audit_cli` tests: `--osv` and `--osv-db x` parse; both together → error.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement. The CLI builds `OnlineOsv` for `--osv`, `OfflineOsv` for `--osv-db`; the UI passes `OnlineOsv` when `setup.osv_online`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): dependency vulnerabilities from OSV, opt-in online with cache and an offline database`.

### Task 4: More token shapes and high-entropy strings

**Files:**
- Modify: `src/security_audit/code.rs` (`TOKEN_SHAPES` `:168`; `scan_text` `:401`; `redact_secrets` `:315`; `CODE_CHECKS`)

**Interfaces:**
- New `TOKEN_SHAPES` entries (detected and redacted): `github_fine_grained` `github_pat_[A-Za-z0-9_]{60,}`, `github_app` `gh[ousr]_[A-Za-z0-9]{36}`, `gitlab_token` `glpat-[A-Za-z0-9_\-]{20}`, `openai_key` `sk-(?:proj-)?[A-Za-z0-9_\-]{32,}`, `anthropic_key` `sk-ant-[A-Za-z0-9_\-]{32,}`, `npm_token` `npm_[A-Za-z0-9]{36}`, `sendgrid_key` `SG\.[A-Za-z0-9_\-]{22}\.[A-Za-z0-9_\-]{43}`, `twilio_key` `SK[0-9a-f]{32}`, `azure_storage_key` `AccountKey=[A-Za-z0-9+/=]{60,}`, `jwt` `eyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}`, `stripe_restricted` `rk_live_[A-Za-z0-9]{16,}`.
- New check `CODE-SEC-004` "High-entropy string that looks like a secret", `Category::Secrets`, Medium, reference "CWE-798", advice like CODE-SEC-001.
  ```rust
  /// Entropi Shannon (bit per karakter).
  pub fn shannon_entropy(s: &str) -> f64;
  /// Token string-literal ≥ 32 karakter dari alfabet base64/base64url dengan entropi ≥ 4.5,
  /// bukan hex murni, bukan UUID, bukan path/URL, dan baris tidak cocok cek rahasia lain.
  fn entropy_secret(line: &str) -> Option<String>; // kunci = nama variabel di kiri `=`/`:` atau "string_literal"
  ```
  Not applied to lockfiles (`deps::is_lockfile`), `*.min.js`, `*.map`, `*.svg`, files under `is_test_path` (those still report Info via the generic rule, so skip entropy there entirely), or lines containing `integrity`, `sha256-`, `sha512-`, `data:image/`. `redact_secrets` replaces such tokens too.

- [ ] **Step 1: Write failing tests** in `code.rs` tests:
  - `new_token_shapes_detected_and_redacted`: one line per shape → `CODE-SEC-001` with the shape key; `redact_line` output contains `«redacted»` and not the token.
  - `entropy_finds_random_secret`: `const signing = "q8Zr2Lx9VbN4tWm7Kp1Hs6Df3Gj0Yc5E";` → `CODE-SEC-004`, excerpt redacted.
  - `entropy_ignores_hashes_uuids_and_lockfiles`: a SHA-256 hex, a UUID, an npm `integrity: sha512-…` line in `package-lock.json`, a `data:image/png;base64,…` line, a line in `dist/app.min.js` → no `CODE-SEC-004`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement; registry count +1.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): more token shapes and high-entropy secret detection`.

### Task 5: Secrets in the git history

**Files:**
- Modify: `src/git/cli.rs` (streaming runner)
- Create: `src/security_audit/history.rs`
- Modify: `src/security_audit/code.rs` (`CODE_CHECKS`), `src/security_audit/run.rs` (`AuditDeps::history`), `src/security_audit/model.rs` (`AuditSetup::scan_history: bool`, default true)

**Interfaces:**
- `git::cli`:
  ```rust
  /// Jalankan git dan baca stdout per baris tanpa menampung semuanya. `on_line` mengembalikan
  /// `false` untuk berhenti. Hasil: `Ok(true)` bila dihentikan oleh `max_bytes`/`on_line`.
  pub fn run_lines(cwd: &Path, args: &[&str], cancel: &AtomicBool, timeout: Duration, max_bytes: u64, on_line: &mut dyn FnMut(&str) -> bool) -> Result<bool, GitError>;
  ```
- `history.rs`:
  ```rust
  pub const MAX_HISTORY_COMMITS: usize = 5_000;
  pub const MAX_HISTORY_BYTES: u64 = 256 * 1024 * 1024;
  #[derive(Debug, Clone, PartialEq)]
  pub struct HistoryHit { pub commit: String /*12 hex*/, pub file: String, pub key: String, pub excerpt: String /*sudah diredaksi*/, pub in_tests: bool }
  /// `git log --all --no-color -p -U0 --no-ext-diff --no-textconv --diff-filter=AM --max-count=5000 --format=%x00%h`
  /// Hanya baris `+` dipindai dengan `secret_key` dan aturan entropi. Hit yang (file, key)-nya
  /// masih ada di `head_hits` dibuang; per (file, key) disimpan commit terbaru.
  pub fn scan_history(root: &Path, head_hits: &[CodeHit], cancel: &AtomicBool) -> (Vec<HistoryHit>, Vec<Skipped>);
  ```
- New check `CODE-SEC-003` "Secret in the git history", `Category::Secrets`, High (Info under test paths), reference "CWE-798; CWE-540", advice "Rotate the credential now; removing it from the current files does not remove it from the history. Rewrite the history (git filter-repo) only after rotating." Target `"<repo> / <file> # <commit>"`, fingerprint `code_fingerprint("CODE-SEC-003", repo, file, key, 0)`, evidence `"commit <commit>: literal secret in `<key>`: <excerpt>"`.
- Truncation (commit or byte cap) → Skipped "only the last 5,000 commits / 256 MB of history were read". Not a git repo → Skipped. Skips lockfiles, `SKIP_DIRS`, binary diffs.
- `AuditDeps::history: &'a dyn Fn(&RepoTarget, &[CodeHit], &AtomicBool) -> (Vec<HistoryHit>, Vec<Skipped>)`; called in stage 2 when `AuditRequest::scan_history`.

- [ ] **Step 1: Write failing tests**:
  - `git::cli` test `run_lines_stops_at_max_bytes` (run `git --version` and `git help -a` in a temp repo).
  - `history_reports_removed_secret_once_without_value`: in a temp dir, `git init`, commit `config.js` with `const apiKey = "AKIA1234567890ABCDEF";`, commit its removal, commit `db.js` with `password = "Sup3rSecretValue!"` (still at HEAD). `scan_history` with `head_hits` from `scan_text` of HEAD files → exactly one hit, file `config.js`, key `aws_access_key`, excerpt lacks `AKIA1234567890ABCDEF`. Skip the test with a message when `git` is not installed.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement; registry count +1.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): find secrets that live on in the git history`.

### Task 6: Dockerfile and docker-compose rules

**Files:**
- Create: `src/security_audit/iac.rs`
- Modify: `src/security_audit/code.rs` (`CODE_CHECKS`; `check_code` calls `iac::check` for tracked Dockerfiles and compose files; `scan_repo` keeps the file texts it already reads only for those names)

**Interfaces:**
- Produces:
  ```rust
  pub fn is_dockerfile(rel: &str) -> bool; // Dockerfile, *.Dockerfile, Dockerfile.*
  pub fn dockerfile_hits(rel: &str, text: &str) -> Vec<CodeHit>;
  pub fn compose_hits(rel: &str, text: &str) -> Vec<CodeHit>;
  ```
  Hits flow through the existing `check_code` loop (same caps, fingerprints and test-path rule).
- Checks (all `Category::Configuration`; references from the CIS Docker Benchmark and OWASP Docker Security Cheat Sheet):

  | ID | Title | Severity | Rule |
  |---|---|---|---|
  | CODE-IAC-001 | Container runs as root | Medium | final stage has no `USER`, or its last `USER` is `root`/`0` |
  | CODE-IAC-002 | Remote script piped to a shell | Medium | `RUN` with `curl`/`wget` piped to `sh`/`bash`, or `ADD http(s)://` |
  | CODE-IAC-003 | Base image not pinned | Low | `FROM image` without a tag, or `:latest`, and no `@sha256:` (stage aliases and `scratch` excluded) |
  | CODE-IAC-004 | Container with host-level privileges | High | compose `privileged: true`, `network_mode: host`, `pid: host`, `cap_add` with `ALL` or `SYS_ADMIN` |
  | CODE-IAC-005 | Docker socket mounted into a container | High | a volume source `/var/run/docker.sock` |
  | CODE-IAC-006 | Database port published on all interfaces | Low | `ports` entry `"5432:5432"`-style without a host IP on a service whose image `compose::image_type` recognises |
- Compose `${VAR}` values are left as written (no substitution needed for these rules). Line numbers: Dockerfile line of the instruction; compose: first line of the matching key found by a text search after the YAML parse (fallback line 1).

- [ ] **Step 1: Write failing tests** in `iac.rs`: one positive and one negative fixture per check (e.g. multi-stage Dockerfile whose final stage has `USER app` → no IAC-001; `ports: ["127.0.0.1:5432:5432"]` → no IAC-006).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement; registry count +6 (total 20).
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): Dockerfile and docker-compose checks`.

### Task 7: HTML security headers

**Files:**
- Modify: `src/security_audit/api.rs` (`API_CHECKS`, `check_api` per-origin block `:677-760`)

**Interfaces:**
- Only responses whose `content-type` starts with `text/html` count ("HTML responses"); an origin with no HTML response gets none of these findings.

  | ID | Title | Severity | Rule (per origin, all answered HTML responses) |
  |---|---|---|---|
  | API-HDR-004 | HTML responses without Content-Security-Policy | Low | no `content-security-policy` header |
  | API-HDR-005 | HTML responses can be framed by other sites | Low | no `x-frame-options` (DENY/SAMEORIGIN) and no CSP `frame-ancestors` |
  | API-HDR-006 | HTML responses without Referrer-Policy | Info | no `referrer-policy` |

  Reference "OWASP API8:2023 Security Misconfiguration; OWASP Secure Headers Project".

- [ ] **Step 1: Write failing tests** in `api.rs` tests: `html_headers_checked_only_for_html` (JSON-only origin → none; HTML without headers → all three; HTML with `content-security-policy: frame-ancestors 'self'` → only HDR-006).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): CSP, framing and Referrer-Policy checks on HTML responses`.

### Task 8: TLS checks

**Files:**
- Create: `src/security_audit/tls.rs`
- Modify: `src/security_audit/api.rs` (`ApiFacts::tls: Vec<TlsFacts>`, `#[serde(default)]`; `API_CHECKS`; `check_api`)
- Modify: `src/security_audit/run.rs` (stage 3: collect TLS facts for each `https://` origin after `collect`, only when probing was allowed; `AuditDeps::tls`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
  pub struct TlsFacts {
      pub origin: String,
      /// Some(true) = server menerima ClientHello TLS 1.0/1.1; None = tidak bisa diuji.
      pub legacy_accepted: Option<bool>,
      /// Kegagalan verifikasi sertifikat (tidak dipercaya, kedaluwarsa, host lain).
      pub cert_error: Option<String>,
      /// Sisa hari sampai `notAfter`.
      pub expires_in_days: Option<i64>,
      /// Alasan bila sebagian tidak bisa dicek.
      pub note: Option<String>,
  }
  /// ClientHello TLS 1.0 (record 0x0301, versi maks 0x0302) dengan SNI dan suite CBC umum,
  /// tulis lewat TcpStream (timeout 5 s), baca header record + ServerHello. `Ok(true)` bila
  /// ServerHello dengan versi ≤ 0x0302, `Ok(false)` bila alert atau versi ≥ 0x0303.
  pub fn legacy_probe(host: &str, port: u16, timeout: Duration) -> Result<bool, String>;
  pub fn client_hello_tls10(host: &str) -> Vec<u8>;
  /// `notAfter` dari sertifikat X.509 DER (UTCTime/GeneralizedTime) dengan pembaca TLV kecil.
  pub fn der_not_after(der: &[u8]) -> Option<chrono::DateTime<chrono::Utc>>;
  /// HEAD ke origin dengan `reqwest::ClientBuilder::tls_info(true)`; sertifikat dari
  /// `TlsInfo::peer_certificate()`. Error verifikasi → `cert_error`.
  pub fn collect_tls(origin: &str) -> TlsFacts;
  ```
- Checks:

  | ID | Title | Severity | Rule |
  |---|---|---|---|
  | API-TLS-001 | Server accepts TLS 1.0 or 1.1 | Medium | `legacy_accepted == Some(true)` |
  | API-TLS-002 | Certificate not trusted, expired or for another host | High | `cert_error.is_some()` |
  | API-TLS-003 | Certificate expires within 30 days | Low | `0 <= expires_in_days < 30` |

  Reference "OWASP API8:2023 Security Misconfiguration; CWE-295 / CWE-326". `None` facts → Skipped with the note, never a finding. Cipher strength is not checked (rustls only negotiates strong suites) — written in "Not yet covered".
- TLS connections count toward `MAX_PROBES` (two per origin); Production without consent → no TLS facts (same Skipped as API probes).

- [ ] **Step 1: Write failing tests** in `tls.rs`:
  - `client_hello_shape`: record type `0x16`, record version `0x0301`, handshake type `0x01`, client version `0x0302`, SNI extension contains the host bytes, lengths consistent.
  - `der_not_after_reads_utc_and_generalized_time`: hand-built minimal TBSCertificate DER (SEQUENCE → [0] version, INTEGER serial, SEQUENCE alg, SEQUENCE issuer, SEQUENCE validity{UTCTime, UTCTime}) → the expected date; a GeneralizedTime variant; truncated input → `None`.
  - `legacy_probe_handles_non_tls_and_silence`: a local `TcpListener` that answers `HTTP/1.1 400` → `Ok(false)` or `Err`, never `Ok(true)`; a listener that accepts and never writes → `Err` within 5.5 s; a listener that replies with a canned ServerHello record `16 03 01 … 02 … 03 01` → `Ok(true)`.
  - `api.rs` test `tls_findings_from_facts`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): TLS legacy protocol and certificate checks`.

### Task 9: SARIF output

**Files:**
- Create: `src/security_audit/sarif.rs`
- Modify: `src/security_audit/report.rs` (new `render_report_file`), `src/security_audit_cli.rs` (`--report x.sarif`, `USAGE`), `src/window_egui/security_audit_ui.rs` (`export` `~:1636`: SARIF filter)

**Interfaces:**
- Produces:
  ```rust
  /// SARIF 2.1.0: hanya temuan aturan; temuan yang diterima diberi `suppressions`.
  pub fn to_sarif(run: &AuditRun, settings: &AuditSettings) -> String;
  // report.rs
  /// Satu pintu untuk semua format: `.sarif` → SARIF, selain itu `render_for_path(build(..))`.
  pub fn render_report_file(path: &str, run: &AuditRun, settings: &AuditSettings, previous: Option<&AuditRun>) -> Vec<u8>;
  ```
- Shape: `{"$schema":"https://json.schemastore.org/sarif-2.1.0.json","version":"2.1.0","runs":[{"tool":{"driver":{"name":"Tabular Security Audit","version":<CARGO_PKG_VERSION>,"informationUri":"https://github.com/…/docs/SECURITY_AUDIT.md","rules":[…]}},"results":[…],"automationDetails":{"id":"tabular-audit/<project id>/<run id>"}}]}`. Rules from `DB_CHECKS`/`API_CHECKS`/`CODE_CHECKS` of the scopes that ran: `id`, `name` (title), `shortDescription.text`, `help.text` (advice + reference), `properties.tags` [category, scope]. Results: `ruleId`, `level` (`error` High/Critical, `warning` Medium, `note` Low/Info), `message.text` (title + evidence), `partialFingerprints.tabularFingerprint/v1`, `properties.severity`. Code findings: `locations[0].physicalLocation.artifactLocation.uri` = `code::finding_file(target)` (repo-relative, forward slashes) and `region.startLine` from the `:line` suffix when present; `CODE-DEP-001` uses the lockfile path; DB/API findings use `logicalLocations[0].name` = target. Accepted → `suppressions: [{"kind":"external","justification":<reason>}]`. AI findings are omitted.
- The `informationUri` uses the repository URL already used in `docs/` (look it up in `README.md`; do not invent one).

- [ ] **Step 1: Write failing tests** in `sarif.rs`: `sarif_is_valid_shape_and_suppresses_accepted` (parse back with `serde_json`; every `ruleId` ∈ rule ids; code finding `uri == "src/db.js"` and `startLine == 12`; accepted finding has a suppression; AI finding absent; a `CODE-SEC-001` finding's `message.text` contains its stored, already redacted evidence verbatim and no other text from the source line).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement; switch the CLI and UI export to `render_report_file`.
- [ ] **Step 4:** → PASS; `cargo test --lib security_audit security_audit_cli` → PASS.
- [ ] **Step 5:** Commit `feat(audit): SARIF 2.1.0 report for code scanning`.

### Task 10: Setup UI, documentation, ADR note

**Files:**
- Modify: `src/window_egui/security_audit_ui.rs` (`setup_panel` `:794`: "Check dependencies online (OSV.dev)" checkbox with the privacy hint "Sends package names and versions to osv.dev; nothing else.", "Scan git history" checkbox; `plan_steps` `:205`: steps "Dependencies" and "Git history"; `start_run` `~:1663`: build `OnlineOsv` when ticked)
- Modify: `docs/SECURITY_AUDIT.md` (tables for all new checks; "Dependencies (OSV)" section with online/offline/cache behaviour and `--osv-db` usage: download `https://osv-vulnerabilities.storage.googleapis.com/<ecosystem>/all.zip`; SARIF and GitHub `upload-sarif` example; update "What is never done" and "Not yet covered"), `docs/adr/0015-security-audit.md` (append a dated "Pembaruan 2026-12 (Wave 6D)" paragraph: check counts 19/19/20, OSV opt-in, still read-only), `docs/WHATS_NEW.md`, roadmap §3.6 item 5.

- [ ] **Step 1:** UI baseline tests (`ui_english_strings`, `ui_glyph_coverage`, `no_block_on_in_ui`).
- [ ] **Step 2:** Implement the setup options (persisted in `AuditSetup`).
- [ ] **Step 3:** UI tests → PASS. Visual check of the setup panel and progress steps (scratch `HOME`/`TABULAR_DATA_DIR`, temporary example).
- [ ] **Step 4:** Docs; full gates; merge to `main`.
- [ ] **Step 5:** Commit `feat(audit): dependency and history options in the audit setup; docs`.

## Left for later

- CVSS vector scoring (today: GHSA severity or Medium).
- Kubernetes manifests, Terraform and Helm rules.
- Cipher-suite enumeration (needs a non-rustls TLS client).
