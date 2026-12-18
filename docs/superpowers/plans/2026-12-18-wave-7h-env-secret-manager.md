# Wave 7H: Env / Secret Manager per Project (outline)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: outline.** Expand each task with `superpowers:writing-plans` before execution.

**Goal:** One matrix per project of variable keys × environments, combining the project's own environments (`Project::environments`, used by SQL, API and tests) and the `.env*` files in its repositories. It shows missing keys, values that differ, and secrets that sit in plain files, and copies keys between environments without ever showing secret values unless the user reveals one.

**Architecture:** Headless `src/env_matrix/`:
- `collect.rs` reads `.env*` files in project repos with `repo_setup::env_files::{environment_for_path :57, parse :84, is_secret :207, is_secret_key :225}`, and project environments from `src/project.rs` (`ProjectEnv` :68, `EnvVar` :52, secret values only through `crate::secrets` on explicit reveal);
- `matrix.rs` builds `EnvMatrix { envs: Vec<EnvColumn>, rows: Vec<KeyRow { key, cells: Vec<Cell { state: Missing|Present{hash}|Secret{in_file: bool}, source } > }> }` and the findings.

UI `src/window_egui/env_matrix_ui.rs`: Project > Environments Matrix tab. Writes only to project environments (keychain for secrets, same path as the project dialog); repo `.env` files are read-only in v1.

**Tech Stack:** existing `repo_setup::env_files`, `secrets`, `sha2` (value fingerprints for "differs" without keeping values in memory longer than needed).

**Spec:** roadmap §4 row 8: "**Env/secret manager per project** (bandingkan `.env` antar environment, deteksi key hilang) | Menyatukan variabel SQL, API, test | M".

## Decisions

- D1 Compare by SHA-256 fingerprint of values (salted per session); the matrix never stores plain values of secret keys; reveal reads one value on demand and hides it after 30 s.
- D2 Repo files are read-only (no surprise edits in a working tree); actions are "Add to project environment", "Copy key to …", "Mark as secret" (moves the value to the keychain).
- D3 Finding kinds: `MissingIn(env)`, `SecretInPlainFile(path)` (a secret-looking key in a committed `.env`, checked with `git ls-files` through `src/git/cli.rs`), `SameValueAcrossProdAndDev` (secret reused across Production and others), `EmptyValue`.

## Review Focus

1. No secret value appears in the UI, logs, session file, AI context or Engram records unless revealed, and reveal is per cell.
2. `.env.example` / templates are shown as the "expected keys" column, not as an environment (`environment_for_file` returns `None` for them; treat separately).
3. Keys differing only in case or with `export ` prefix are normalized consistently with `env_files::parse`.
4. A committed `.env` with secrets is flagged even if the working copy is gitignored later (checks `git ls-files`, not `.gitignore`).
5. Copying a secret key between project environments writes the keychain entry and fails visibly (`toasts.error`) if the keychain is unavailable, never stores it in the project JSON.

## Tasks (outline)

1. **Collector** (`collect.rs`): `pub fn collect(repo_roots, project: &Project) -> Vec<EnvSource>`; tests with temp repos (`.env`, `.env.production`, `deploy/staging/.env`, `.env.example`).
2. **Matrix + findings** (`matrix.rs`): `pub fn build(sources) -> EnvMatrix`, `pub fn findings(&EnvMatrix) -> Vec<EnvFinding>`; tests per finding kind.
3. **Committed-secret check**: `git ls-files --error-unmatch` per file in a background job; test with a temp git repo.
4. **Project env writes**: `pub fn add_key(project, env, key, value: SecretOrPlain) -> Result<(), ProjectError>` reusing `project::save` and `secrets`; tests with the encrypted-file fallback.
5. **UI tab**: matrix grid (keys rows, env columns, `Tone` per state, `ICON_KEY`, `ICON_LOCK`, `ICON_VISIBILITY`), findings list, actions; reveal timer.
6. **Menu/palette/docs** (`"Project: Environments Matrix"`), `AGENTS.md` row, user guide.

## Left for later

Writing `.env` files, Vault/1Password/Doppler providers, sync of the matrix to a team (project environments already sync through the shared project).
