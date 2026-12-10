# Add Many Repository Folders at Once — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In the Git sidebar, "Add local folder…" and "Add folder & set up everything…" accept many folders in one go (multi-select in the native dialog, or one parent folder that holds the repositories), and the setup scans run as a bounded queue with no lost review plans.

**Architecture:** A headless helper in `src/repo_setup/folders.rs` turns the user's selection into a deduplicated list of repository folders (a folder that is inside a repo counts as that repo; a folder that is not expands to its direct child repos). The GUI layer (`git_jobs::add_folders`, `repo_setup_jobs::start_many`) adds all of them to the active project in one store save and pushes one `Job` per repository; `tick` launches at most `MAX_CONCURRENT_SCANS` discovery threads at a time and the review window shows finished plans one after another from a queue instead of overwriting the single `review` slot.

**Tech Stack:** Rust, `eframe`/`egui`, `rfd 0.17` (`FileDialog::pick_folders`), existing `repo_setup::discover`, `git::ops::discover_root`.

**Spec:** No separate spec. The request (user, 2026-12-10): *"di sidebar git, saat add aku pilih 'Add Folders & Setup Everything' ini cuma bisa satu folder project. Padahal aku punya puluhan folder yang mau aku add. Itu harus add satu-satu. Buat biar bisa add banyak folder repo."* Interpreted as: both add entries of the Git sidebar **+** menu, plus the other two callers of `repo_setup_jobs::pick_and_start` (menu bar, Connections sidebar "Add from Git Folder…"), must accept many folders. The "Git Folder" tab of the Add New Connection dialog (one folder, one project name) stays single-folder and is out of scope.

## Global Constraints

- Code comments and doc comments in Bahasa Indonesia; UI strings and `docs/` in English (`tests/ui_english_strings.rs`).
- Icons only via `egui_icons::icons::ICON_*` (`tests/ui_glyph_coverage.rs`); no new icons are needed here.
- `src/repo_setup/` stays headless: no `Tabular`, no `egui`, no `rfd`.
- No git CLI call per child folder when expanding a parent: existence of a `.git` entry (file or directory) decides; `discover_root` (spawns `git`) is used only once per selected folder, as today.
- Never report a failed store save as success: `git.save_store()` errors go to `toasts.error`.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all --check` must stay clean. Format only the files you touch with `rustfmt <file>` (not `cargo fmt`, see memory `cargo-fmt-formats-whole-crate`).
- iOS (`platform_ios_dialogs.rs`) and Android (`lib.rs` stub) `FileDialog` must gain `pick_folders` so the crate still builds there.

## Review Focus

1. **A parent folder with no git children** (user picks `~/Projects` that only has loose files): nothing is added and one error toast names the folder. Test in Task 1 (`skips_folder_without_repos`).
2. **The same repository chosen twice** (selected directly and again as a child of its parent, or already in the sidebar): one entry, no duplicate store row. Test in Task 1 (`dedupes_same_repo`) and Task 3 (`add_folders_saves_once_and_dedupes`).
3. **Cancel on a scan that has not started yet** (30 repos queued, user cancels number 20 in Background Processes): the job ends as "Cancelled" without ever spawning a thread. Test in Task 4 (`launchable_skips_cancelled_waiting_jobs`).
4. **Review mode with many repositories** ("Review before applying" on, 30 scans finish within a second): every plan is shown, in order, one window at a time; closing one shows the next. Test in Task 4 (`review_queue_keeps_every_plan`).
5. **A subfolder inside a repository** (user picks `repo/backend`): treated as that repository, not expanded into its children. Test in Task 1 (`folder_inside_repo_is_the_repo`).

---

### Task 1: Headless folder expansion

**Files:**
- Create: `src/repo_setup/folders.rs`
- Modify: `src/repo_setup/mod.rs` (add `pub mod folders;`)

**Interfaces:**
- Produces:
  ```rust
  /// Hasil pemetaan pilihan user ke folder repository.
  #[derive(Debug, Default, PartialEq, Eq)]
  pub struct ExpandedFolders {
      /// Folder repository (atau folder di dalamnya), urutan pilihan user, tanpa duplikat.
      pub repos: Vec<PathBuf>,
      /// Folder pilihan yang bukan repository dan tidak berisi repository anak.
      pub skipped: Vec<PathBuf>,
  }
  pub fn expand_repo_folders(selected: &[PathBuf]) -> ExpandedFolders;
  /// `true` bila `dir` atau salah satu induknya memuat entri `.git` (file atau direktori).
  pub fn is_inside_repo(dir: &Path) -> bool;
  ```
  Rules: a selected folder with `is_inside_repo` → pushed as is (callers resolve the root with `discover_root`, as `add_folder` does today). Otherwise its direct child directories, sorted by file name, whose name does not start with `.` and that contain a `.git` entry → pushed. If that yields nothing → `skipped`. Deduplication by `canonicalize()` (fall back to the raw path when it fails).

- [ ] **Step 1: Write the failing tests** in `src/repo_setup/folders.rs` under `#[cfg(test)]`, using `std::env::temp_dir().join(format!("tabular-folders-<name>-{}", std::process::id()))` like `fingerprint.rs` does, creating `.git` directories with `std::fs::create_dir_all`:

```rust
#[test] fn folder_inside_repo_is_the_repo()      // selected = [repo/backend] → repos == [repo/backend], skipped empty
#[test] fn parent_expands_to_child_repos()        // parent/{a/.git, b/.git, c (no .git), .hidden/.git} → repos == [parent/a, parent/b]
#[test] fn skips_folder_without_repos()           // parent/{x, y} without .git → repos empty, skipped == [parent]
#[test] fn dedupes_same_repo()                    // selected = [parent, parent/a] → parent/a appears once
#[test] fn git_file_counts_as_repo()              // child/.git is a file (worktree/submodule) → included
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test --lib repo_setup::folders`
Expected: compile error, `folders` module not found.

- [ ] **Step 3: Implement `expand_repo_folders` and `is_inside_repo`** in `src/repo_setup/folders.rs`; add `pub mod folders;` to `src/repo_setup/mod.rs`. Log nothing (paths may be private).

- [ ] **Step 4: Run tests**

Run: `cargo test --lib repo_setup::folders`
Expected: 5 passed.

- [ ] **Step 5: Commit**

```bash
git add src/repo_setup/folders.rs src/repo_setup/mod.rs
git commit -m "feat(repo-setup): expand pilihan folder ke daftar repository (headless)"
```

---

### Task 2: `pick_folders` on every platform's `FileDialog`

**Files:**
- Modify: `src/lib.rs` (Android stub, after `pick_folder` near line 231)
- Modify: `src/platform_ios_dialogs.rs` (after `pick_folder` near line 294)

**Interfaces:**
- Produces: `pub fn pick_folders(self) -> Option<Vec<PathBuf>>` on both stubs, matching `rfd::FileDialog::pick_folders` (desktop uses the real `rfd`, nothing to add there).
  - Android: returns `None`.
  - iOS: `present_picker(PickKind::Folder, &[]).filter(|p| !p.is_empty())` (the iOS folder picker is single-select; one folder in a `Vec` is correct).

- [ ] **Step 1: Add both methods** with a one-line Indonesian doc comment each.

- [ ] **Step 2: Verify the desktop build still compiles and the method exists on real rfd**

Run: `cargo check 2>&1 | tail -3` and `grep -n "pub fn pick_folders" ~/.cargo/registry/src/*/rfd-0.17*/src/file_dialog.rs`
Expected: `Finished`, and one grep hit.

- [ ] **Step 3: Commit**

```bash
git add src/lib.rs src/platform_ios_dialogs.rs
git commit -m "feat(dialogs): pick_folders pada stub FileDialog iOS/Android"
```

---

### Task 3: `git_jobs::add_folders` — many repos, one store save

**Files:**
- Modify: `src/window_egui/git_jobs.rs:755-787` (`add_folder`)

**Interfaces:**
- Produces:
  ```rust
  /// Tambahkan banyak folder repository ke project aktif; store disimpan sekali.
  /// Mengembalikan root repository yang berhasil ditambahkan (urutan masukan, tanpa duplikat).
  pub fn add_folders(t: &mut Tabular, dirs: &[PathBuf]) -> Vec<PathBuf>;
  /// Resolusi root saja, tanpa menyentuh `Tabular`: dipisah agar bisa diuji.
  fn resolve_roots(dirs: &[PathBuf]) -> (Vec<PathBuf>, Vec<(PathBuf, String)>);  // (roots dedup by same_dir, (dir, error message) per failure)
  ```
  `add_folder(t, dir)` stays and becomes `add_folders(t, std::slice::from_ref(dir))` so the five existing callers keep working.
  Behaviour of `add_folders`: resolve roots; one `toasts.error` per failed folder (same message as today); `store.add_to_project` per root; `save_store()` once; `reload_repos` once; expand every added repo; `focus_repo` on the first one only.

- [ ] **Step 1: Write the failing test** in `git_jobs.rs` `#[cfg(test)]` (temp dir pattern from Task 1, but these need a real `git init`, so create the repos with `crate::git::ops::init`):

```rust
#[test] fn resolve_roots_dedupes_and_reports_non_repos()
// dirs = [repo1, repo1/sub, plain] → roots == [repo1], errors has one entry whose path is plain and whose message contains "not inside a git repository"
```

- [ ] **Step 2: Run to verify it fails**

Run: `cargo test --lib git_jobs::tests::resolve_roots`
Expected: FAIL, `resolve_roots` not found.

- [ ] **Step 3: Implement `resolve_roots` and `add_folders`; rewrite `add_folder` as the one-element wrapper.**

- [ ] **Step 4: Run the test and the lint gates**

Run: `cargo test --lib git_jobs::tests::resolve_roots && cargo clippy --all-targets -- -D warnings`
Expected: PASS, clippy clean.

- [ ] **Step 5: Commit**

```bash
git add src/window_egui/git_jobs.rs
git commit -m "feat(git): add_folders menambah banyak repository dengan satu simpan store"
```

---

### Task 4: Bounded scan queue and review queue in `repo_setup_jobs`

**Files:**
- Modify: `src/window_egui/repo_setup_jobs.rs` (`Job` at 83, `RepoSetupState` at 113, `start_in_project` at 416, `pick_and_start` at 404, `tick` at 540, `handle_plan` at 612, `render_review` at 1869)
- Modify: `src/repo_setup/discover.rs:61` (derive `Default` on `SetupPlan`)

**Interfaces:**
- Consumes: `repo_setup::folders::expand_repo_folders`, `git_jobs::add_folders` (Task 3).
- Produces:
  ```rust
  /// Maksimum discovery yang berjalan bersamaan; sisanya menunggu di antrean.
  const MAX_CONCURRENT_SCANS: usize = 3;
  /// Pilih folder (boleh banyak, atau satu folder induk) lalu tambahkan dan setup semuanya.
  pub fn pick_and_start(t: &mut Tabular);                       // signature unchanged, now multi
  /// Tambahkan `dirs` ke project aktif (git_jobs::add_folders) lalu antrekan setup untuk tiap root.
  pub fn start_many(t: &mut Tabular, dirs: &[PathBuf]);
  /// Toast untuk folder yang dilewati; dipakai pick_and_start dan git_sidebar.
  pub fn report_skipped(t: &mut Tabular, skipped: &[PathBuf]);
  ```
  - `Job` gains `spawned: bool`. `start_in_project` no longer spawns the thread; it pushes the `Job` with `spawned: false` and step text `"Waiting for a free slot"` (status `ProgressStatus::Active`, the enum has only Active/Done/Error) when a slot is not free, or calls `launch(t, id)` right away. Duplicate check also matches un-spawned jobs (already true: `result.is_none()`).
  - `fn launchable(jobs: &[Job], max: usize) -> Vec<u64>`: ids of jobs with `!spawned && result.is_none() && !cancel`, in order, up to `max - running` where running = `spawned && result.is_none()`. Pure, tested.
  - `fn pump(t)`: called from `tick` after `poll`. For every waiting job whose `cancel` flag is set → `finish_job(t, id, Err("Cancelled"))`. Then `launch` each id from `launchable`. `launch` sets `spawned = true`, replaces steps with `active_step("Reading .env, docker-compose and config files, scanning routes")`, resets `started`, spawns the existing thread body.
  - `RepoSetupState` gains `review_queue: VecDeque<(Box<SetupPlan>, Option<String>)>`. `handle_plan` in review mode: if `review.is_some()` push to the queue, else set `review`/`review_project` as today. `render_review`: after Apply or Cancel/close, pop the queue front into `review`/`review_project`. Window title becomes `"Set up {name} (1 of N)"` when the queue is not empty, N = queue len + 1.
  - `report_skipped`: one `toasts.error` — `"{n} folder(s) are not git repositories and contain none: {names joined by ", "}"` using file names, max 5 names then `"…"`. Zero skipped → no toast.
  - `pick_and_start`: `pick_folders()` with title `"Select git repositories to set up (or a folder that contains them)"`; `expand_repo_folders`; `report_skipped`; `start_many`.
  - `start_many`: `let roots = git_jobs::add_folders(t, dirs)`; `start(t, &root, true)` per root; if `roots.len() > 1`, `toasts.info(format!("Setting up {} repositories. See Background Processes.", roots.len()))`.

- [ ] **Step 1: Write the failing tests** in `repo_setup_jobs.rs` `#[cfg(test)]` (construct `Job` directly; `fn job(id, spawned, cancelled, done) -> Job` helper in the test module):

```rust
#[test] fn launchable_respects_max()                     // 3 running spawned + 5 waiting, max 3 → []
#[test] fn launchable_fills_free_slots_in_order()        // 1 running + waiting ids [7,8,9], max 3 → [7,8]
#[test] fn launchable_skips_cancelled_waiting_jobs()     // waiting [7 (cancel=true), 8], max 3 → [8]
#[test] fn review_queue_keeps_every_plan()               // RepoSetupState::default(); push 3 plans via a new `fn enqueue_review(st: &mut RepoSetupState, plan, project)`; assert review is plan 1 and queue len 2; `fn next_review(st)` after taking review → review is plan 2, queue len 1; again → plan 3, queue empty; again → review None
```
  `enqueue_review` and `next_review` operate on `&mut RepoSetupState` so `handle_plan`/`render_review` call them and the test needs no `Tabular`. `SetupPlan` does not derive `Default`: add `#[derive(Default)]` to it in `src/repo_setup/discover.rs` (every field type already implements `Default`), so the test can write `SetupPlan { name: "a".into(), ..Default::default() }`.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test --lib repo_setup_jobs::tests`
Expected: compile errors for `launchable`, `enqueue_review`, `next_review`, `spawned`.

- [ ] **Step 3: Implement** the state changes, `launchable`, `pump`, `launch`, `enqueue_review`, `next_review`, `report_skipped`, `start_many`, and switch `pick_and_start` to multi-select. Keep `start` and `start_in_project` signatures unchanged.

- [ ] **Step 4: Run tests and lints**

Run: `cargo test --lib repo_setup_jobs::tests && cargo clippy --all-targets -- -D warnings`
Expected: 4 passed, clippy clean.

- [ ] **Step 5: Commit**

```bash
git add src/window_egui/repo_setup_jobs.rs src/repo_setup/discover.rs
git commit -m "feat(repo-setup): antrean scan terbatas, antrean review, pick_and_start multi-folder"
```

---

### Task 5: Git sidebar menu uses multi-select

**Files:**
- Modify: `src/window_egui/git_sidebar.rs:161-205` (`repo_menu`, the two add buttons)
- Modify: `src/window_egui/git_prefs.rs:247` (help text)

**Interfaces:**
- Consumes: `git_jobs::add_folders`, `repo_setup_jobs::{start_many, report_skipped}`, `repo_setup::folders::expand_repo_folders`.

- [ ] **Step 1: Change the two buttons**
  - Label `"Add local folders…"`, dialog title `"Select git repositories (or a folder that contains them)"`, `pick_folders()` → `expand_repo_folders` → `report_skipped` → `git_jobs::add_folders`.
  - Label `"Add folders & set up everything…"`, hover text appends `" Select several folders at once, or one parent folder that contains your repositories."`, then `pick_folders()` → `expand_repo_folders` → `report_skipped` → `repo_setup_jobs::start_many`.
  - Update the sentence in `git_prefs.rs:247` to say `"Add folders & set up everything"`.

- [ ] **Step 2: Run the UI string gates and a compile check**

Run: `cargo test --test ui_english_strings --test ui_glyph_coverage && cargo clippy --all-targets -- -D warnings && rustfmt --check src/window_egui/git_sidebar.rs src/window_egui/git_prefs.rs`
Expected: all pass.

- [ ] **Step 3: Manual check (macOS)**: `cargo run`, Git tab > **+** > "Add folders & set up everything…", Cmd-click three repositories: three "Set up …" entries appear in Background Processes, at most three "Reading…" at once, each finishes with its own summary toast. Pick a parent folder containing repos: its children are added. Pick a folder with none: one error toast, nothing added.

- [ ] **Step 4: Commit**

```bash
git add src/window_egui/git_sidebar.rs src/window_egui/git_prefs.rs
git commit -m "feat(git-sidebar): tambah banyak folder repository sekaligus"
```

---

### Task 6: Documentation

**Files:**
- Modify: `docs/REPO_SETUP.md` ("Start" section, lines 8-24, and the paragraph after it)

- [ ] **Step 1: Update the docs**
  - Bullet "**Git** tab > **+** > **Add folders & set up everything…**" followed by: "Select several repositories at once, or one parent folder: every direct subfolder that is a git repository is added. Folders that are neither are listed in one message and skipped."
  - After "The scan runs in the background…": "Tabular scans up to three repositories at a time; the rest wait in Background Processes. With **Review before applying** on, the plans are shown one after another."

- [ ] **Step 2: Verify the whole gate once**

Run: `cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test`
Expected: all clean. (The `perf_big_document` test is load-sensitive; rerun it alone if it is the only failure.)

- [ ] **Step 3: Commit**

```bash
git add docs/REPO_SETUP.md
git commit -m "docs(repo-setup): tambah banyak folder sekaligus, antrean scan"
```
