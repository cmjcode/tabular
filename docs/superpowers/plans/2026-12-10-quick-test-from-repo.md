# Business Flows dari Repository untuk Quick Test — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Satu tombol "Read the repository" di form Quick test: AI membaca repo project, menemukan alur bisnis lintas endpoint, server, dan cara login; Tabular mengecek server dan login; user mengonfirmasi kartu berbahasa biasa; alur tersimpan milik project dan tes berjalan per alur.

**Architecture:** Dua modul headless baru: `src/business_flows.rs` (model + penyimpanan per project, pola `data_checks.rs`) dan `src/http_test_repo_plan.rs` (prompt, parser, pengecekan server/login, job background memakai `repo_scan::{choose_source, resolve_repo, ai_workspace, ask_ai}`). `integration_test_jobs.rs` menyimpan job per suite; `integration_test_quick.rs` menggambar kartu usulan dan daftar alur; `integration_test_ui.rs` menerapkan hasil ke `QuickSetup` lalu menjalankan pipeline Quick test yang ada tanpa mengubahnya; Results mendapat kartu per alur. Business flows ikut payload terenkripsi `sync::sync_projects::SharedProject` dan digabung saat pull menurut `BusinessFlowSet.updated_at` sendiri; langkah alur di-resolve ke request lokal lewat method + path karena id request berbeda di tiap komputer.

**Tech Stack:** Rust, egui/eframe, serde_json, `ai_assistant::ChatBackend`, `http_send::send_blocking`.

**Spec:** `docs/superpowers/specs/2026-12-10-quick-test-from-repo-design.md` (baca dulu; keputusan rancangan 1–10 dirujuk sebagai K1–K10). Latar Quick test: `docs/adr/0012-integration-test-quick-mode.md`.

## Global Constraints

- Komentar/doc-comment kode **Bahasa Indonesia**; teks UI dan docs user **English** (`tests/ui_english_strings.rs`).
- Ikon `egui_icons::icons::ICON_*`, bukan emoji/glyph (`tests/ui_glyph_coverage.rs`).
- `src/business_flows.rs` dan `src/http_test_repo_plan.rs` tidak boleh `use crate::window_egui`.
- Tidak ada jaringan/AI/disk di render path; semua di thread job, UI polling di `jobs::tick`.
- Tidak ada `unwrap()` di jalur I/O/jaringan; log `log::warn!("[BUSINESS_FLOWS] ...")` / `"[QUICK_REPO] ..."`.
- Simpan gagal → `t.toasts.error(...)` (UI) atau `persist_notice::report` (headless); tidak pernah dilaporkan berhasil.
- Password/secret tidak masuk prompt, jawaban, file store, log. Teks bebas dari AI lewat `repo_endpoints::redact_code_secrets`.
- Production: pengecekan server/login dan "Use this and run" ditolak (`jobs::is_production`).
- Field baru pakai `#[serde(default)]`; `suite_fingerprint` tidak diubah.
- CI: `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test`. Format per file: `rustfmt --edition 2024 <file>`.
- Fitur baru mendapat entri menu bar.
- `BusinessFlowSet` dibagikan ke tim (K16): tidak boleh memuat password, token, hasil pengecekan server/login, atau pilihan centang (K19).
- Kode yang memakai langkah alur selalu me-resolve lewat `business_flows::resolve_step` (K15), tidak pernah mencocokkan `request_id` langsung.

## Review Focus

1. **AI menyebut request id yang tidak ada di katalog** → id dibuang, alur tanpa id valid dibuang, tidak ada alur tersisa → error "The AI did not match any flow to the project's API requests." (Task 2: `parse_drops_unknown_ids`, `parse_errors_when_no_flow_left`)
2. **Jawaban AI berisi password** (dari seeder/`.env`) → field `password`/`pass`/`token` tidak dibaca, bukti disamarkan. (Task 2: `parse_ignores_secrets`)
3. **Environment atau suite sudah punya base URL** → tidak ditimpa; server dicek pakai nilai yang sama dengan yang akan dijalankan (K13); kartu menulis asalnya. (Task 3: `effective_base_url_priority`, `precheck_uses_env_base_url`; Task 5: `apply_keeps_env_base_url`, `apply_keeps_suite_base_url`)
4. **Server mati / login salah saat prechek** → kartu tetap tampil dengan ✗ dan alasan; "Use this and run" nonaktif dengan hover alasan, "Use without running" tetap aktif. (Task 3: `precheck_reports_unreachable`; Task 6: `accept_run_blocked_when_server_unreachable`)
5. **Rekan tim menerima alur, tapi id request di komputernya berbeda** (request hasil pull memakai id server) → langkah tetap ketemu lewat method + path; langkah yang memang tidak ada tampil "Not in your API requests yet"; set dari tim tidak hilang hanya karena project-nya sendiri tidak berubah. (Task 1: `resolve_step_falls_back_to_route`; Task 7: `pull_newer_flows_replace_even_when_project_skipped`)

Juga dites walau tidak masuk lima besar: store rusak/tidak bisa ditulis (Task 1 `load_tolerates_corrupt_file`, `save_requires_project_id`).

---

### Task 1: Model dan penyimpanan Business Flows

**Files:**
- Create: `src/business_flows.rs`
- Modify: `src/lib.rs` (tambah `pub mod business_flows;` di dekat `pub mod data_checks;`)
- Test: inline

**Interfaces:**
- Consumes: `crate::directory::{get_app_data_dir, write_file_atomically}`, `http_tests::FolderCatalog`, `http_collection::SavedRequest`, `repo_endpoints::{saved_request_key, route_key}`.
- Produces:
  ```rust
  #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct FlowRequest { pub request_id: String, pub method: String, pub path: String, #[serde(default)] pub purpose: String }
  #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct BusinessFlow { pub id: String, pub title: String, #[serde(default)] pub why: String, pub steps: Vec<FlowRequest> }
  #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct FlowServer { pub folder_id: String, pub base_url: String, #[serde(default)] pub evidence: String }
  #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct FlowLogin { pub request_id: String, #[serde(default)] pub user_hint: String, #[serde(default)] pub evidence: String }
  #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct BusinessFlowSet {
      pub project_id: String,
      #[serde(default)] pub summary: String,
      #[serde(default)] pub servers: Vec<FlowServer>,
      #[serde(default)] pub login: Option<FlowLogin>,
      #[serde(default)] pub flows: Vec<BusinessFlow>,
      #[serde(default)] pub notes: Vec<String>,
      #[serde(default)] pub repo_key: Option<String>,
      #[serde(default)] pub generated_at: String,   // RFC 3339
      #[serde(default)] pub backend: String,
      #[serde(default)] pub partial: bool,          // AI hanya melihat cuplikan
      /// K17: detik Unix, dinaikkan tiap set disimpan dari "Use this…"; dasar penggabungan sync.
      #[serde(default)] pub updated_at: i64,
  }
  /// K15: request lokal untuk satu langkah: id sama lebih dulu, lalu
  /// `repo_endpoints::saved_request_key(req) == repo_endpoints::route_key(&step.method, &step.path)`.
  pub fn resolve_step<'a>(step: &FlowRequest, catalogs: &'a [FolderCatalog]) -> Option<(&'a FolderCatalog, &'a SavedRequest)>;
  /// Jumlah langkah alur yang ter-resolve di komputer ini.
  pub fn resolved_count(flow: &BusinessFlow, catalogs: &[FolderCatalog]) -> usize;
  impl BusinessFlowSet {
      pub fn assign_ids(&mut self);                 // "bf_1", "bf_2", … untuk id kosong, tanpa bentrok
      /// K11: alur dengan judul sama (trim, case-insensitive) dengan alur di `previous` mewarisi id-nya;
      /// sisanya mendapat id di atas nomor terbesar yang pernah ada di `previous` maupun `self`.
      /// Judul kembar dalam `self` diberi akhiran " (2)", " (3)".
      pub fn inherit_ids(&mut self, previous: &BusinessFlowSet);
      pub fn flow(&self, id: &str) -> Option<&BusinessFlow>;
  }
  pub fn flows_dir() -> PathBuf;                     // <data dir>/business_flows
  pub fn load_set(project_id: &str) -> BusinessFlowSet;
  pub fn load_set_in(dir: &Path, project_id: &str) -> BusinessFlowSet;
  pub fn save_set(set: &BusinessFlowSet) -> Result<(), String>;
  pub fn save_set_in(dir: &Path, set: &BusinessFlowSet) -> Result<(), String>;
  ```

- [ ] **Step 1: Tulis tes yang gagal**

```rust
#[test] fn save_and_load_round_trip()        // tempdir; set dengan 2 flow → load_set_in sama persis
#[test] fn load_missing_file_is_empty()      // project tanpa file → default dengan project_id terisi
#[test] fn load_tolerates_corrupt_file()     // tulis "{not json" → default, tidak panic
#[test] fn save_requires_project_id()        // project_id "" → Err berisi "project"
#[test] fn assign_ids_fills_only_empty()     // ["", "bf_7", ""] → ["bf_1", "bf_7", "bf_2"]
#[test] fn inherit_ids_keeps_id_for_same_title() {
    // previous: bf_1 "Create a vendor", bf_3 "Approve a PO"; new: "approve a po ", "Create a vendor", "Cancel a PO"
    // → ids ["bf_3", "bf_1", "bf_4"]
}
#[test] fn inherit_ids_suffixes_duplicate_titles()  // new: "Pay", "Pay", "Pay" → judul "Pay", "Pay (2)", "Pay (3)"
#[test] fn file_name_is_sanitised()          // project_id "a/b c" → file "a_b_c.json"
#[test] fn resolve_step_prefers_same_id()     // step request_id "r1" ada di katalog → request r1
#[test] fn resolve_step_falls_back_to_route() {
    // step { request_id: "local_123", method: "POST", path: "/vendors" }; katalog berisi request id "srv_9"
    // POST http://x/vendors → resolve ke srv_9
}
#[test] fn resolve_step_none_when_missing()   // method/path tidak ada → None
#[test] fn old_set_without_updated_at_loads() // JSON tanpa updated_at → 0
```

- [ ] **Step 2: Jalankan, pastikan gagal**

Run: `cargo test --lib business_flows`
Expected: gagal kompilasi.

- [ ] **Step 3: Implementasi** mengikuti `src/data_checks.rs` baris `checks_dir`…`save_set_in` (fungsi `safe_id` disalin, bukan diekspor, agar modul tetap mandiri).

- [ ] **Step 4: Jalankan, pastikan lulus**

Run: `cargo test --lib business_flows` → PASS.

- [ ] **Step 5: Commit**

```bash
rustfmt --edition 2024 src/business_flows.rs
git add src/business_flows.rs src/lib.rs
git commit -m "feat(business-flows): model dan penyimpanan alur bisnis per project"
```

---

### Task 2: Prompt dan parser usulan

**Files:**
- Create: `src/http_test_repo_plan.rs`
- Modify: `src/lib.rs` (`pub mod http_test_repo_plan;`)
- Test: inline

**Interfaces:**
- Consumes: Task 1 (`BusinessFlowSet`, `BusinessFlow`, `FlowRequest`, `FlowServer`, `FlowLogin`), `http_tests::{FolderCatalog, catalog_text}`, `http_ai::extract_json`, `repo_scan::PromptMode`, `repo_endpoints::redact_code_secrets`, `http_test_quick::request_path`.
- Produces:
  ```rust
  pub const MAX_FLOWS: usize = 8;
  pub const MAX_STEPS_PER_FLOW: usize = 12;
  pub fn build_plan_prompts(catalogs: &[FolderCatalog], mode: PromptMode, hints: &str) -> (String, String);
  /// `project_id` diisi ke set; id alur diisi `assign_ids`; method/path tiap step diambil dari katalog.
  pub fn parse_plan_reply(reply: &str, catalogs: &[FolderCatalog], project_id: &str) -> Result<BusinessFlowSet, String>;
  ```

- [ ] **Step 1: Tulis tes yang gagal**

Fixture `catalog()`: satu `FolderCatalog { folder_id: "f1", folder_name: "Shop API", base_var: "base_url_shop_api", base_url: "http://staging.example.com", requests }` (`base_url` katalog adalah origin nyata request tersimpan, lihat `FolderCatalog::from_folder`/`common_origin`, bukan placeholder) dengan request `r_login` (POST /auth/login), `r_vendor_create` (POST /vendors), `r_vendor_get` (GET /vendors/:id), `r_vendor_delete` (DELETE /vendors/:id). Format JSON yang diminta dari AI:

```json
{"summary":"Purchasing app","servers":[{"folder_id":"f1","base_url":"http://localhost:8080","evidence":".env.example PORT=8080"}],
 "login":{"request_id":"r_login","user_hint":"admin@example.com","evidence":"database/seeders/UserSeeder.php"},
 "flows":[{"title":"Create and remove a vendor","why":"Vendors are needed before orders",
           "steps":[{"request_id":"r_vendor_create","purpose":"create a vendor"},{"request_id":"r_vendor_get","purpose":"read it back"},{"request_id":"r_vendor_delete","purpose":"remove it"}]}],
 "notes":["Needs a seeded admin"]}
```

```rust
#[test] fn parse_reads_full_plan()            // semua field; steps[0].method == "POST", path == "/vendors"; flows[0].id == "bf_1"; project_id terisi
#[test] fn parse_drops_unknown_ids()          // step r_ghost dibuang; login r_ghost → None; server folder "fx" dibuang
#[test] fn parse_errors_when_no_flow_left()   // Err berisi "did not match any flow"
#[test] fn parse_accepts_fenced_reply()       // prosa + ```json … ``` → Ok
#[test] fn parse_rejects_prose_only()         // Err, tidak panic
#[test] fn parse_rejects_non_http_base_url()  // "file:///etc", "localhost:8080" → server dibuang; trailing "/" dibuang
#[test] fn parse_ignores_secrets()            // login {"password":"secret123"}, evidence "DB_PASSWORD=hunter2" → Debug output tanpa kedua string
#[test] fn parse_caps_counts_and_lengths()    // 12 flow → 8; 20 step → 12; title 500 char → ≤120 char (potong per char)
#[test] fn parse_dedups_steps_in_flow()       // [a, b, a] → [a, b]
#[test] fn prompt_lists_catalog_and_rules() {
    let (sys, user) = build_plan_prompts(&[catalog()], PromptMode::ReadRepo, "");
    assert!(user.contains("id=r_vendor_create"));
    assert!(sys.contains("Never include passwords"));
    // Aturan "one group per flow" milik instruksi generator langkah (Task 5), bukan prompt ini.
    assert!(!sys.contains("one group per flow"));
}
```

- [ ] **Step 2: Jalankan, pastikan gagal** — `cargo test --lib http_test_repo_plan`.

- [ ] **Step 3: Implementasi**

- System prompt (English) memuat: peran ("You read a code repository and describe its business flows so a junior developer can understand and test them"), "Use only request ids from the catalog", "A flow is a user journey across several requests, ordered create → read → update → delete; give each step a one-line purpose in plain English", "Find the server base URL in config files (.env.example, docker-compose, framework config) and cite the file", "Find the sign-in request and a test username from seeders or fixtures; **never include passwords, tokens or secrets**", "Reply with ONLY one JSON object" + format di atas. Mode `ReadRepo`: "Read the repository in the current directory yourself." Mode `Snippets`: "You cannot read files; use the excerpts below."
- User prompt: `"Endpoint catalog:\n" + catalog_text(catalogs)` + (Snippets, hints tidak kosong) `"\nRepository excerpts:\n" + hints`.
- Batas panjang: `summary` 300, `title` 120, `why`/`evidence`/`user_hint`/`purpose` 200, `notes` ≤5×200.

- [ ] **Step 4: Jalankan, pastikan lulus** — PASS.

- [ ] **Step 5: Commit**

```bash
rustfmt --edition 2024 src/http_test_repo_plan.rs
git add src/http_test_repo_plan.rs src/lib.rs
git commit -m "feat(integration-test): prompt dan parser usulan business flows dari repository"
```

---

### Task 3: Pengecekan server/login dan job background

**Files:**
- Modify: `src/http_test_repo_plan.rs`
- Test: inline

**Interfaces:**
- Consumes: `repo_scan::{choose_source, resolve_repo, ai_workspace, ask_ai, step, RepoJobEvent, PromptMode, MAX_FILE_BYTES, redact}`, `repo_endpoints::scan_routes`, `http_test_quick::{login_step, probe_login, candidate_for, find_request}`, `http_send::{RequestSpec, send_blocking}`, `ai_assistant::ChatBackend`.
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum ServerCheck { Reachable(u16), Unreachable(String), NotChecked(String) }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum LoginCheck { SignedIn(String /* token target atau "no token" */), Failed(String), NotChecked(String) }
  /// K13: asal URL efektif, urutan prioritas.
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum UrlSource { Environment, Suite, Repository, SavedRequests }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct ServerRow { pub folder_id: String, pub base_var: String, pub url: String, pub source: UrlSource, pub check: ServerCheck }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct Precheck { pub servers: Vec<ServerRow>, pub login: LoginCheck }
  /// URL efektif satu katalog (K13): env → suite → usulan AI → `catalog.base_url`.
  pub fn effective_base_url(catalog: &FolderCatalog, proposal: Option<&str>, env_vars: &HashMap<String, String>,
                            suite_vars: &[(String, String)]) -> (String, UrlSource);
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct RepoPlan { pub set: BusinessFlowSet, pub precheck: Precheck }

  pub struct RepoPlanInput {
      pub project_id: String,
      pub repo_path: Option<String>, pub repo_url: Option<String>,
      pub catalogs: Vec<FolderCatalog>,
      /// Variabel environment project (nama → nilai); password login ikut di sini bila tersimpan di keychain.
      pub env_vars: HashMap<String, String>,
      /// `suite.variables` apa adanya (dipisah dari env supaya asal URL bisa dilaporkan, K13).
      pub suite_vars: Vec<(String, String)>,
      pub backend: ChatBackend, pub backend_label: String,
      pub cache_root: PathBuf,
      /// `true` = lewati pengecekan jaringan (Production atau tes).
      pub skip_checks: bool,
  }
  pub type RepoPlanEvent = RepoJobEvent<RepoPlan>;
  pub struct RepoPlanHandle { pub rx: mpsc::Receiver<RepoPlanEvent>, cancel: Arc<AtomicBool> }
  impl RepoPlanHandle { pub fn cancel(&self); }
  pub fn spawn_repo_plan(input: RepoPlanInput) -> RepoPlanHandle;
  pub fn collect_hints(root: &Path, cancel: &AtomicBool) -> String;
  /// Dipisah agar bisa dites dengan `send` palsu.
  pub fn precheck(set: &BusinessFlowSet, catalogs: &[FolderCatalog], env_vars: &HashMap<String, String>,
                  suite_vars: &[(String, String)], send: &dyn Fn(RequestSpec) -> HttpClientResponse) -> Precheck;
  ```

- [ ] **Step 1: Tulis tes yang gagal**

```rust
#[test] fn collect_hints_reads_config_and_routes()  // tempdir: README.md, .env.example (PORT=8080, DB_PASSWORD=hunter2), routes/api.php → berisi "PORT=8080" dan "/vendors", tanpa "hunter2", ≤ 50_000 byte
#[test] fn precheck_reports_unreachable()           // send palsu: error Some("connection refused") → ServerCheck::Unreachable berisi "connection refused"; login NotChecked("no saved password") bila vars tanpa login_password
#[test] fn effective_base_url_priority() {
    // env ada → (env, Environment); hanya suite → (suite, Suite); hanya usulan → (usulan, Repository);
    // tidak ada → (catalog.base_url, SavedRequests)
}
#[test] fn precheck_uses_env_base_url()             // env_vars base_url_shop_api=http://10.0.0.5:9000 → ServerRow.url == itu, source Environment, usulan AI diabaikan
#[test] fn precheck_signs_in_with_saved_password()  // vars login_user/login_password; send palsu: 200 + body {"token":"x"} → LoginCheck::SignedIn("json:$.token")
#[test] fn spawn_reports_missing_repo()             // repo_path "/nonexistent/xyz" → Finished(Err(_)); ChatBackend dibangun literal seperti fixture tes `repo_scan.rs` (`let backend = ChatBackend {`), AiBackend::Api, api_key kosong; gagal sebelum AI
```

- [ ] **Step 2: Jalankan, pastikan gagal.**

- [ ] **Step 3: Implementasi**

- `collect_hints`: README* (4 KB), `.env.example|.env.sample|.env.dist` (bukan `.env`), `docker-compose*.yml`, maks 5 file bernama `*seed*`/`*fixture*` (4 KB tiap), daftar route `scan_routes` (`METHOD path  file:line`); semua lewat `redact_code_secrets`; berhenti di 50 000 byte.
- `precheck`: satu `ServerRow` per katalog (bukan per usulan), URL dari `effective_base_url` dengan usulan AI untuk `folder_id` itu bila ada; `send(RequestSpec)` GET tanpa auth, timeout bawaan `send_blocking`; `error.is_some()` → Unreachable, selain itu Reachable(status) (4xx tetap "reachable"). Login: `vars` = env ditimpa suite; bila `set.login` ada dan `vars` punya `login_user` + `login_password` → `login_step` + `probe_login` dengan vars; `Ok(p)` → SignedIn(`p.token_target.unwrap_or("no token")`), `Err(e)` → Failed(e); tanpa password → NotChecked("no saved password"); tanpa login usulan → NotChecked("no sign-in request found").
- `spawn_repo_plan`: thread; langkah: "Preparing the repository" → `choose_source`+`resolve_repo` → `ai_workspace` → (Snippets) "Reading config and routes" → "Asking {label} about the app's flows" → `ask_ai` → `parse_plan_reply` → (bukan `skip_checks`) "Checking the server and sign-in" → `precheck(.., &send_blocking)`; `skip_checks` → semua NotChecked("skipped"). `set.repo_key = repo_scan::repo_key_for(url, path)`, `generated_at` RFC 3339, `backend = label`, `partial = mode == Snippets`. Error → `Finished(Err(redact(e)))`; cancel → `Err("Cancelled")`.

- [ ] **Step 4: Jalankan, pastikan lulus.**

- [ ] **Step 5: Commit**

```bash
rustfmt --edition 2024 src/http_test_repo_plan.rs
git add src/http_test_repo_plan.rs
git commit -m "feat(integration-test): job membaca repository dengan pengecekan server dan login"
```

---

### Task 4: Wiring job di `integration_test_jobs.rs`

**Files:**
- Modify: `src/window_egui/integration_test_jobs.rs`
- Modify: `src/http_repo.rs` (`fn diagrams_dir` → `pub(crate) fn diagrams_dir`)

**Interfaces:**
- Consumes: Task 3; `backend(t)`, `project_catalogs`, `project_vars`, `suite_project`, `is_production`, `repo_scan::default_cache_root`.
- Produces:
  ```rust
  pub struct RepoPlanJob { pub handle: RepoPlanHandle, pub started: Instant, pub status: String, pub result: Option<Result<RepoPlan, String>> }
  // IntegrationTestUi: pub repo_plans: HashMap<String, RepoPlanJob>  (kunci suite id)
  pub struct RepoRef { pub repo_path: Option<String>, pub repo_url: Option<String>, pub label: String, pub folder_id: Option<String> }
  pub fn project_repo(t: &Tabular, suite: &HttpTestSuite) -> Option<RepoRef>;
  pub fn start_repo_plan(t: &mut Tabular, suite: &HttpTestSuite) -> Result<(), String>;
  pub fn cancel_repo_plan(t: &mut Tabular, suite_id: &str);
  pub fn repo_plan_status(t: &Tabular, suite_id: &str) -> Option<String>;
  pub fn take_repo_plan(t: &mut Tabular, suite_id: &str) -> Option<Result<RepoPlan, String>>;
  /// FlowCard diagram per request id (untuk "what happens inside"); dibaca dari file cache diagram, maks sekali per 30 s per project (cache di IntegrationTestUi).
  pub fn flow_cards_by_request(t: &mut Tabular, suite: &HttpTestSuite) -> HashMap<String, FlowCard>;
  ```

- [ ] **Step 1: Implementasi**

- `project_repo`: folder workspace project (filter sama `project_catalogs`, rekursif `children`): pertama `local_repo_path()` yang `is_dir()`, lalu `shared_repo_url()`, lalu `suite_project(..).repo_url`. `label` = path atau URL lewat `repo_scan::redact`.
- `start_repo_plan`: tolak bila job suite jalan ("The AI is already reading the repository"), tanpa project ("Add the suite to a project to read its repository"), tanpa repo ("The project has no repository. Set one on an API folder or in the project settings."), katalog kosong (`NO_API_MESSAGE`), `backend(t)` gagal. `vars` = `project_vars` + `suite.variables` (suite menimpa). `skip_checks = is_production(..)`.
- `start_repo_plan` juga: `env_vars = project_vars(..)`, `suite_vars = suite.variables.clone()`.
- `take_repo_plan`: pada `Ok(plan)`, sebelum dikembalikan panggil `plan.set.inherit_ids(&business_flows::load_set(project_id))` (K11) supaya UI menerima id stabil.
- `tick`: kuras `rx`; `Progress` → `status`; `Finished(r)` → `result`. Job selesai milik suite tanpa tab terbuka dibuang.
- `pub fn endpoint_job_state(t: &Tabular, folder_id: &str) -> EndpointJobState` dengan `enum EndpointJobState { None, Running, Failed(String) }`, dibaca lewat accessor baru `http_repo::endpoint_job_state(t, folder_id)` (`pub(crate)`, membaca `HttpRepoUi.endpoints: Vec<EndpointWindow>` yang privat; K14). Bila `EndpointWindow` belum menyimpan pesan gagal setelah job berakhir, tambahkan field di sana. Fungsi di `integration_test_jobs.rs` hanya meneruskan.
- `flow_cards_by_request`: `http_repo::diagrams_dir(t)` → `repo_links::load_diagram_files` → semua `state.flow_cards` dengan `request_id` Some.

- [ ] **Step 2: Verifikasi** — `cargo check && cargo clippy --all-targets -- -D warnings` bersih.

- [ ] **Step 3: Commit**

```bash
rustfmt --edition 2024 src/window_egui/integration_test_jobs.rs src/http_repo.rs
git add src/window_egui/integration_test_jobs.rs src/http_repo.rs
git commit -m "feat(integration-test): job usulan repository per suite dan indeks flow card"
```

---

### Task 5: `QuickSetup.flow_ids`, katalog per alur, instruksi generator, hasil per alur

**Files:**
- Modify: `src/http_test_quick.rs`
- Modify: `src/http_test_repo_plan.rs` (`apply_plan`)
- Test: inline

**Interfaces:**
- Consumes: Task 1 (`BusinessFlowSet`, `BusinessFlow`), Task 3 (`RepoPlan`), `QuickSetup`, `FolderCatalog`, `http_tests::{TestRun, StepResult, StepOutcome}`.
- Produces:
  ```rust
  // http_test_quick.rs
  // QuickSetup: #[serde(default, skip_serializing_if = "Vec::is_empty")] pub flow_ids: Vec<String>,
  /// Langkah di-resolve dengan `business_flows::resolve_step` (K15); yang tidak ter-resolve dilewati.
  pub fn catalogs_for_flows(all: &[FolderCatalog], flows: &[&BusinessFlow], login_request_id: Option<&str>) -> Vec<FolderCatalog>;
  /// "Test these user flows. Make one group per flow, named exactly as the flow title:\n1. <title> — <purpose 1> (<id lokal>), <purpose 2> (<id lokal>)…\n"
  /// Id yang ditulis adalah id request LOKAL hasil `resolve_step`; langkah tak ter-resolve tidak ditulis.
  pub fn flows_instructions(flows: &[&BusinessFlow], catalogs: &[FolderCatalog]) -> String;
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum FlowOutcome { Passed, FailedAt(String /* nama langkah */), NotRun }
  /// Per alur: hasil dari `run.results` dengan `group == flow.title`; tanpa hasil → NotRun.
  pub fn flow_outcomes(flows: &[&BusinessFlow], run: &TestRun) -> Vec<(String /* flow id */, FlowOutcome)>;

  // http_test_repo_plan.rs
  #[derive(Debug, Clone, Default, PartialEq, Eq)]
  pub struct PlanApplied {
      /// Variabel suite yang DITAMBAHKAN (K13: hanya bila env dan suite belum punya nama itu). Tidak pernah mengganti nilai yang ada.
      pub set_vars: Vec<(String, String)>,
      pub user_hint: Option<String>,
  }
  /// Isi `setup` dari usulan: login, folders (katalog tempat langkah alur terpilih ter-resolve), areas kosong, depth Flows, flow_ids = id alur dengan selected[i] true.
  pub fn apply_plan(plan: &RepoPlan, selected: &[bool], catalogs: &[FolderCatalog], env_vars: &HashSet<String>,
                    suite_vars: &[(String, String)], setup: &mut QuickSetup) -> PlanApplied;
  /// K12: hapus langkah lama yang `group`-nya sama dengan salah satu judul alur (beserta langkah yang `cleanup_for` menunjuk ke sana). `s_login` tidak disentuh.
  pub fn remove_flow_steps(suite: &mut HttpTestSuite, titles: &[&str]) -> usize;
  /// Buang `flow_ids` yang tidak ada di `set`.
  pub fn prune_flow_ids(setup: &mut QuickSetup, set: &BusinessFlowSet);
  ```

- [ ] **Step 1: Tulis tes yang gagal**

```rust
// http_test_quick.rs
#[test] fn old_setup_json_without_flow_ids_loads()
#[test] fn catalogs_for_flows_keeps_flow_requests_and_login()   // flow [r_vendor_create], login r_login → katalog f1 tepat {r_login, r_vendor_create}
#[test] fn catalogs_for_flows_empty_returns_all()
#[test] fn flows_instructions_names_groups_by_title()           // berisi "named exactly as the flow title" dan "1. Create and remove a vendor — create a vendor (r_vendor_create)"
#[test] fn flows_instructions_uses_local_ids()                  // langkah request_id "author_1" POST /vendors; katalog lokal id "srv_9" → teks berisi "(srv_9)", tidak berisi "author_1"
#[test] fn catalogs_for_flows_resolves_by_route()               // sama seperti di atas → katalog berisi srv_9
#[test] fn flow_outcomes_maps_groups() {
    // run.results: group "Create and remove a vendor": Passed, Failed(name "Delete vendor"); group lain → NotRun
    // → [("bf_1", FailedAt("Delete vendor")), ("bf_2", NotRun)]
}
// http_test_repo_plan.rs
#[test] fn apply_fills_setup_from_plan()        // login_request_id Some("r_login"), login_by_ai false, depth Flows, folders ["f1"], flow_ids ["bf_1"], set_vars [("base_url_shop_api","http://localhost:8080")], user_hint Some(..)
#[test] fn apply_keeps_env_base_url()           // env berisi base_var → set_vars kosong
#[test] fn apply_keeps_suite_base_url()         // suite_vars berisi base_var → set_vars kosong (nilai suite tidak diganti)
#[test] fn apply_unselected_flow_not_in_ids()   // selected [false] → flow_ids kosong
#[test] fn remove_flow_steps_drops_group_and_its_cleanup() {
    // steps: s_login; "Create vendor" group "Create and remove a vendor"; cleanup cleanup_for="Create vendor" group ""; "List PO" group "Other"
    // remove_flow_steps(.., &["Create and remove a vendor"]) == 2; tersisa s_login dan "List PO"
}
#[test] fn prune_flow_ids_drops_missing()       // flow_ids ["bf_1","bf_9"], set hanya bf_1 → ["bf_1"]
#[test] fn apply_without_login_keeps_choice()   // set.login None → login_request_id tidak berubah
#[test] fn apply_keeps_focus()
```

- [ ] **Step 2: Jalankan, pastikan gagal.**
- [ ] **Step 3: Implementasi.** `flow_outcomes`: hasil group dalam urutan eksekusi; `Error|Failed|Blocked` pertama → `FailedAt(name)`; semua Passed/Skipped dan ≥1 hasil → Passed.
- [ ] **Step 4: Jalankan, pastikan lulus.**
- [ ] **Step 5: Commit**

```bash
rustfmt --edition 2024 src/http_test_quick.rs src/http_test_repo_plan.rs
git add src/http_test_quick.rs src/http_test_repo_plan.rs
git commit -m "feat(integration-test): alur terpilih membatasi katalog, instruksi group per alur, hasil per alur"
```

---

### Task 6: Kartu usulan, daftar alur, dan pipeline di UI

**Files:**
- Modify: `src/window_egui/integration_test_quick.rs`
- Modify: `src/window_egui/integration_test_ui.rs` (`Live`/`snapshot`, `sync_from_app`, `quick_view`, `Act`, `apply`, `quick_continue`, `report_view`)
- Test: inline di `integration_test_quick.rs`

**Interfaces:**
- Consumes: Task 4 (`start_repo_plan`, `cancel_repo_plan`, `repo_plan_status`, `take_repo_plan`, `project_repo`, `flow_cards_by_request`), Task 5 (`apply_plan`, `catalogs_for_flows`, `flows_instructions`, `flow_outcomes`), Task 1 (`business_flows::{load_set, save_set}`), `jobs::project_catalogs`, `jobs::project_var_names`, `http_repo::{request, RepoAction::AutoDocumentEndpoints}`.
- Produces:
  ```rust
  // QuickForm, field baru:
  pub plan: Option<RepoPlan>, pub plan_selected: Vec<bool>, pub plan_error: Option<String>,
  pub plan_applied: Option<PlanApplied>,
  /// Alur project yang tersimpan (dimuat di load_quick_form).
  pub flows: BusinessFlowSet,
  pub open_flows: HashSet<String>,
  /// Setelah "Find endpoints": mulai membaca repo begitu katalog terisi.
  pub pending_repo_plan: bool,
  impl QuickForm {
      pub fn set_plan(&mut self, plan: RepoPlan);                 // plan_selected semua true, plan_error None
      pub fn accept_plan(&mut self, catalogs: &[FolderCatalog], env_vars: &HashSet<String>,
                         suite_vars: &[(String, String)], now: i64) -> (BusinessFlowSet, PlanApplied);
      // apply_plan → setup; user_hint mengisi `user` bila kosong; set.updated_at = now (K17); flows = set; plan = None
      pub fn run_blocker(&self) -> Option<String>;                 // Some bila server Unreachable atau login Failed di precheck
  }
  // QuickView, field baru:
  pub repo_label: Option<&'a str>, pub repo_status: Option<&'a str>, pub in_project: bool (sudah ada),
  pub flow_cards: &'a HashMap<String, FlowCard>, pub flow_outcomes: &'a [(String, FlowOutcome)],
  // QuickAct baru:
  ReadRepo, CancelRepo, AcceptPlan { run: bool }, DiscardPlan, FindEndpoints,
  ```

- [ ] **Step 1: Tulis tes yang gagal**

```rust
#[test] fn accept_plan_fills_user_only_when_empty()
#[test] fn accept_plan_returns_set_and_clears_plan()       // 2 alur, plan_selected[1]=false → setup.flow_ids == ["bf_1"], set.flows.len()==2, set.updated_at == now, plan None
#[test] fn accept_run_blocked_when_server_unreachable()    // precheck Unreachable → run_blocker Some berisi "server"; Reachable + login Failed → Some berisi "sign-in"; semua ok/NotChecked → None
```

- [ ] **Step 2: Jalankan, pastikan gagal** — `cargo test --lib integration_test_quick`.

- [ ] **Step 3: Implementasi UI** (teks UI persis, English)

Bar di bawah judul form (tanpa stage aktif):
- repo ada, tidak berjalan: `{ICON_AUTO_AWESOME} Read the repository` + `weak("Let AI read {repo_label}, find the app's flows and fill this form.")`; nonaktif bila `ai_ready` Err (hover alasan) atau suite tanpa project; bila katalog kosong tombol memicu `FindEndpoints` dan hover "The project has no API requests yet. Tabular finds them in the repository first."
- berjalan: `Spinner` + `repo_status` + `Cancel`.
- tanpa repo: `weak("Set a repository on an API folder or in the project to let AI fill this form.")`.
- `plan_error` → label `theme_danger`.
- `flows.flows` tidak kosong: tombol kecil `Read the repository again`.

Kartu usulan (`form.plan` ada) menggantikan bagian 1–3:
```
What the AI found                                   [Discard]
Purchasing app for vendors and purchase orders.
Server
  Shop API  http://localhost:8080                   ✓ responding (HTTP 200)
            from .env.example (PORT=8080)
Sign in
  POST /auth/login as admin@example.com             ✓ signed in, token at json:$.data.token
            AuthController::login · account from database/seeders/UserSeeder.php
Flows to test
  [x] Create and remove a vendor                    ▸
        POST   /vendors        create a vendor      what happens inside: auth → validate → insert vendors
                               app/Http/Controllers/VendorController.php:42
        GET    /vendors/:id    read it back
        DELETE /vendors/:id    remove it
  [x] Create a purchase order and approve it        ▸ 4 requests
Notes: Needs a seeded admin user.
[▶ Use this and run]  [Use without running]
```
- ✓/✗ pakai `ICON_CHECK_CIRCLE` (`theme_success`) / `ICON_ERROR` (`theme_danger`); NotChecked → `ICON_HELP` weak + alasan.
- "what happens inside": dari `flow_cards[request_id]`: judul langkah `FlowStep.title` digabung " → " (maks 6), lalu `FlowCard.source`. Tanpa card: tampilkan `SavedRequest.description` (bila ada) dan `source`.
- `Use this and run` nonaktif bila `run_blocker()` Some atau Production (hover alasan); `Use without running` selalu aktif bila ≥1 alur dicentang.

Bagian 3 "What to test" setelah ada `flows`: checkbox per alur (judul, ▸ membuka request + penjelasan seperti di kartu) di atas checklist folder, `weak("Flows from the repository. The folders below are used when no flow is checked.")`. Centang mengubah `setup.flow_ids`.
- Langkah yang `resolve_step`-nya `None` tampil weak dengan `method path` dan teks "Not in your API requests yet"; alur dengan `resolved_count == 0` checkbox-nya nonaktif dengan hover "None of this flow's requests are in your API workspace. Sync HTTP requests or find endpoints in the repository."
- Bila set berasal dari tim (`flows.backend` diisi dan project punya `owner_id`), tampilkan `weak("Shared with the project. Read by {backend} on {generated_at tanggal}.")`.
- Project baca-saja (`Project::is_read_only`) dan ada kartu usulan: catatan `weak("This project is shared read-only. Your flows stay on this computer and are replaced when the owner updates them.")` (K18).

Results (`report_view`), kartu `Flows` di atas "What to fix" bila `flow_outcomes` tidak kosong: per alur `title` + `Passed` (success) / `Failed at: <step>` (danger) / `Not run` (weak).

`integration_test_ui.rs`:
- `load_quick_form`: `quick_form.flows = business_flows::load_set(project_id)` (kosong tanpa project).
- `snapshot`: `repo_label`, `repo_status`, `flow_cards` (dari `jobs::flow_cards_by_request`), `flow_outcomes` (dari `last_run` + alur `setup.flow_ids`).
- `sync_from_app`: `take_repo_plan` → Ok → `set_plan`; Err → `plan_error`. K14: bila `pending_repo_plan` → `jobs::endpoint_job_state(t, folder_id)`: `Running` → tunggu; `None` → reset tanda lalu `start_repo_plan` (katalog kosong setelah job selesai → `plan_error` = `NO_API_MESSAGE`); `Failed(e)` → reset tanda, `plan_error = Some(e)`.
- `load_quick_form`: setelah memuat `flows`, `prune_flow_ids(&mut setup, &flows)`.
- `apply`: `ReadRepo` → katalog kosong → jalur `FindEndpoints`; selain itu `start_repo_plan` (Err → `plan_error`); `CancelRepo`; `AcceptPlan{run}` → `(set, applied) = accept_plan(.., chrono::Utc::now().timestamp())`; `business_flows::save_set(&set)` Err → `toasts.error`, kembalikan `plan` ke form (tidak hilang), berhenti; Ok → tambahkan `applied.set_vars` ke `suite.variables` (hanya nama yang belum ada, K13), `st.mark()`, `save`, bila `run` → `quick_start`; `DiscardPlan` → `plan = None`; `FindEndpoints` → `http_repo::request(ctx, RepoAction::AutoDocumentEndpoints { folder_id })` untuk `project_repo(..).folder_id` (tanpa folder → toast error "Set the repository on an API folder to find endpoints"), `pending_repo_plan = true`, toast info "Finding endpoints in the repository. The AI reads the flows when that is done."
- `quick_continue` cabang `Flows`: alur = `flows.flows` yang id-nya di `setup.flow_ids`; bila tidak kosong → `remove_flow_steps(&mut suite, judul alur)` (K12), katalog `catalogs_for_flows(..)`, `text = flows_instructions(..) + text`; selain itu perilaku lama.
- Kartu: baris server menulis asal URL menurut `ServerRow.source`: "from the project environment" / "from the suite" / "from {evidence}" / "from the saved requests".

- [ ] **Step 4: Jalankan tes + gate** — `cargo test --lib integration_test_quick && cargo test --test ui_english_strings --test ui_glyph_coverage && cargo clippy --all-targets -- -D warnings`.

- [ ] **Step 5: Cek visual** (memory "Cek visual egui via screenshot"): example sementara merender `quick_ui::render` dengan `RepoPlan` fixture (2 alur, server ✓, login ✗) dan satu `FlowCard`; `HOME` dan `TABULAR_DATA_DIR` ke scratch; pastikan tidak ada kotak "tofu", teks tidak terpotong, tombol run nonaktif dengan hover. Hapus example sebelum commit.

- [ ] **Step 6: Commit**

```bash
rustfmt --edition 2024 src/window_egui/integration_test_quick.rs src/window_egui/integration_test_ui.rs
git add src/window_egui/integration_test_quick.rs src/window_egui/integration_test_ui.rs
git commit -m "feat(integration-test): kartu usulan dari repository, daftar alur, hasil per alur"
```

---

### Task 7: Sync business flows ke tim

**Files:**
- Modify: `src/sync/sync_projects.rs` (`SharedProject`, `build_shared`, fungsi gabung baru, tes)
- Modify: `src/window_egui/project_ui.rs` (`apply_pulled`)
- Test: inline di `sync_projects.rs` (modul tes yang sudah ada, lihat tes `checksum` di sekitar baris 278)

**Interfaces:**
- Consumes: Task 1 (`BusinessFlowSet`, `load_set_in`, `save_set_in`, `flows_dir`).
- Produces:
  ```rust
  // SharedProject, field baru:
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub business_flows: Option<BusinessFlowSet>,
  /// K17: `true` bila set remote harus menggantikan set lokal.
  pub fn should_replace_flows(local: &BusinessFlowSet, remote: &BusinessFlowSet) -> bool;   // remote.updated_at > local.updated_at && !remote.flows.is_empty()
  /// Terapkan set remote ke store lokal; mengembalikan `true` bila menulis.
  pub fn apply_pulled_flows(dir: &Path, project_id: &str, remote: Option<&BusinessFlowSet>) -> Result<bool, String>;
  ```

- [ ] **Step 1: Tulis tes yang gagal**

```rust
#[test] fn build_shared_includes_flows()          // store tempdir berisi set project p1 → build_shared(...).business_flows Some, flows sama
#[test] fn build_shared_without_flows_is_none()   // tidak ada file → None (payload lama tidak berubah)
#[test] fn checksum_changes_when_flows_change()   // dua payload beda hanya di flows → checksum beda
#[test] fn old_payload_without_flows_parses()     // JSON SharedProject tanpa business_flows → None
#[test] fn should_replace_only_when_newer()       // remote 200 vs local 100 → true; 100 vs 200 → false; sama → false; remote kosong → false
#[test] fn pull_newer_flows_replace_even_when_project_skipped() {
    // apply_pulled_flows(dir, "p1", Some(remote updated_at 200)) dengan store lokal updated_at 100 → Ok(true), load_set_in == remote
    // (fungsi ini tidak bergantung pada merge_action project)
}
#[test] fn pulled_flows_keep_local_project_id()   // remote.project_id "other" → tersimpan dengan project_id "p1"
```

- [ ] **Step 2: Jalankan, pastikan gagal** — `cargo test --lib sync_projects`.

- [ ] **Step 3: Implementasi**

- `build_shared`: `business_flows = Some(load_set_in(&app_dir.join("business_flows"), &project.id))` bila set punya alur, selain itu `None`. Pakai `flows_dir()` di produksi; `build_shared` sudah menerima `app_dir`, jadi turunkan dir dari situ agar tes bisa memakai tempdir (`business_flows::flows_dir()` harus sama dengan `get_app_data_dir().join("business_flows")`).
- `checksum`: tidak diubah selain memastikan `business_flows` ikut di-serialize (sudah otomatis).
- `apply_pulled_flows`: `None` → `Ok(false)`; load lokal; `should_replace_flows` → simpan salinan remote dengan `project_id` lokal → `Ok(true)`.
- `project_ui::apply_pulled`: panggil `sync_projects::apply_pulled_flows(&flows_dir, &remote.id, item.shared.business_flows.as_ref())` **sebelum** `if action == MergeAction::Skip { continue; }`, supaya alur baru dari tim tetap masuk walau project-nya tidak berubah (K17). Err → `log::warn!("[BUSINESS_FLOWS] ...")` + `persist_notice::report("business_flows", Level::Warning, ...)`. Hitung ke `changed` bila `Ok(true)`.
- Project yang id lokalnya dipetakan beda dari id remote: ikuti id yang dipakai `apply_pulled` untuk `project::save` (`remote.id`).

- [ ] **Step 4: Jalankan, pastikan lulus** — `cargo test --lib sync_projects && cargo clippy --all-targets --features collab -- -D warnings`.

- [ ] **Step 5: Commit**

```bash
rustfmt --edition 2024 src/sync/sync_projects.rs src/window_egui/project_ui.rs
git add src/sync/sync_projects.rs src/window_egui/project_ui.rs
git commit -m "feat(sync): business flows ikut payload project dan digabung menurut updated_at"
```

---

### Task 8: Menu, dokumentasi, ADR

**Files:**
- Modify: `src/window_egui/app_menu.rs`
- Modify: `src/window_egui/integration_test_ui.rs` (`pub fn open_quick_from_repo(t: &mut Tabular)`)
- Create: `docs/adr/0013-business-flows-from-repository.md`
- Modify: `docs/PROJECTS.md` (bagian sharing: business flows ikut sync), `docs/HTTP_API_REPOSITORY.md` (subbagian "Let AI fill the quick test from the repository"), `AGENTS.md` (baris Integration testing: tambah `src/business_flows.rs`, `src/http_test_repo_plan.rs`; tabel Layout baris baru "Business flows")

- [ ] **Step 1: Menu + palette.** Setelah `Item("Integration Tests", "Project: Integration Tests", None)`: `Item("Quick Test from Repository (AI)", "Project: Quick Test from Repository", None)`; deskripsi `"Let AI read the project repository and propose a quick test"`; dispatch → `open_quick_from_repo(t)` = `open_quick_start(t, Vec::new())` lalu `jobs::start_repo_plan` (Err → `toasts.error`).
- [ ] **Step 2: ADR 0013** (Bahasa Indonesia, format ADR 0012): Konteks, Keputusan = K1–K19 spec, Konsekuensi (store baru `business_flows/`, field `SharedProject::business_flows`, `QuickSetup::flow_ids`, resolusi method+path, penggabungan seluruh set yang terbaru menang, mutu tergantung backend, mode API key hanya cuplikan, tahap 2 diagram/AI chat/MCP). Docs English: dari mana repo, apa yang dibaca, apa yang dicek, password tidak pernah dibaca/dikirim/dibagikan, environment tidak ditimpa, tiga tombol, hasil per alur, alur dibagikan ke tim lewat project yang di-share. `docs/PROJECTS.md`: tambahkan business flows ke daftar isi yang ikut sync project.
- [ ] **Step 3: Gate penuh** — `cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo clippy --all-targets --features collab -- -D warnings && cargo test` (bila `perf_big_document` gagal di suite penuh, jalankan sendiri; tes itu sensitif beban).
- [ ] **Step 4: Commit**

```bash
git add src/window_egui/app_menu.rs src/window_egui/integration_test_ui.rs docs/adr/0013-business-flows-from-repository.md docs/HTTP_API_REPOSITORY.md docs/PROJECTS.md AGENTS.md
git commit -m "docs+menu: Quick Test from Repository (AI), ADR 0013 business flows"
```
