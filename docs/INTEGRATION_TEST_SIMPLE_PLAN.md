# Rencana: Integration Test yang mudah dipakai

> **Status (2026-12-09): diterapkan.** Catatan lokasi: helper headless Quick test ada di
> `crates/tabular-core/src/http_test_quick.rs` (bukan `http_tests.rs`), form di
> `src/window_egui/integration_test_quick.rs`, temuan di `crates/tabular-core/src/http_test_findings.rs`.
> Keputusan dicatat di `docs/adr/0012-integration-test-quick-mode.md`.


Status: **DISETUJUI, belum dikerjakan.** Belum ada kode yang ditulis.
Tanggal: 2026-12-09 · Branch saat diskusi: `main` (commit `db71278`)

Dokumen ini ditulis untuk programmer atau model AI yang akan mengerjakannya tanpa ikut
diskusi awal. Semua nama fungsi dan file sudah dicek terhadap kode pada commit di atas.
Nomor baris tidak dicantumkan karena cepat basi; cari berdasarkan nama fungsi.

---

## 1. Latar belakang dan keputusan

Keluhan pemilik produk: menu Integration Test **sulit dipakai, UI rumit, langkahnya terlalu
panjang**. Yang diinginkan: isi sedikit data (server, login, apa yang mau dites), lalu
aplikasi mengetes sendiri dengan AI dan melaporkan **apa yang error dan harus diperbaiki**.

Keputusan yang sudah diambil (2026-12-09):

1. **Tidak membangun Web App Testing (otomasi browser) sekarang.** Mesin browser adalah
   produk tersendiri dan tidak menyelesaikan keluhan di atas. Kebutuhan itu untuk sementara
   dipenuhi agen eksternal lewat MCP Tabular.
2. **Menyempurnakan Integration Test yang ada.** Mesin headless-nya (runner, cleanup,
   validasi AI, codefix, laporan) sudah lengkap dan tidak diubah perilakunya. Yang dikerjakan
   adalah alur pakai dan cara hasil disajikan.

### Target yang bisa diukur

- Dari tab kosong sampai laporan pertama: **satu form, satu tombol**, tanpa perlu mengerti
  istilah phase, group, extract, atau assertion.
- Setelah run, layar pertama yang terlihat adalah **daftar hal yang harus diperbaiki**,
  masing-masing dengan penyebab, siapa yang salah (tes, API, atau environment), dan satu
  tombol tindakan.
- Editor langkah yang sekarang tetap ada dan tetap lengkap, tetapi bukan layar pertama.
- Laporan Markdown/HTML, CLI, dan MCP ikut memuat daftar "yang harus diperbaiki".

### Yang TIDAK dikerjakan

- Tidak ada otomasi browser, tidak ada dependensi baru.
- Format file suite tidak berubah kecuali field tambahan dengan `serde(default)`.
- Semantik runner tidak berubah: urutan eksekusi, cleanup terjamin, residue, preflight,
  penyamaran rahasia (ADR 0006).
- Tidak menghapus fitur yang ada. Yang berpindah tempat disebut eksplisit di bawah.

---

## 2. Kondisi kode saat ini

### File yang terlibat

| File | Baris | Isi |
|---|---|---|
| `crates/tabular-core/src/http_tests.rs` | 5353 | Model suite, runner, lint, prompt AI, parser jawaban AI |
| `crates/tabular-core/src/http_test_db.rs` | 890 | Langkah database (`StepKind`, `DbQueryStep`) |
| `crates/tabular-core/src/http_test_validate.rs` | ~800 | Validasi: run nyata + perbaikan AI maksimal 3 putaran |
| `crates/tabular-core/src/http_test_codefix.rs` | ~700 | Usulan perbaikan kode API di git worktree |
| `crates/tabular-core/src/http_test_report.rs` | 1420 | Statistik, verdict, Markdown/HTML/JUnit/JSON |
| `crates/tabular-core/src/http_test_cli.rs` | 458 | `tabular test list|run` |
| `crates/tabular-core/src/agent/test_tools.rs` | 710 | Tool MCP: `list_test_suites`, `run_test_suite`, `get_test_run` |
| `src/window_egui/integration_test_ui.rs` | 4962 | Seluruh UI tab |
| `src/window_egui/integration_test_jobs.rs` | 1287 | Job background (run, generate, validasi, codefix) |
| `src/http_repo.rs` | | Jendela lama "Generate Integration Tests" (`render_test_gen`) |

### Alur UI sekarang (`integration_test_ui.rs`)

- `render_active_tab` memanggil `toolbar`, `ai_bar` (bila dibuka), `status_banners`, lalu
  salah satu dari tiga tampilan `View::{Steps, Report, History}`.
- `View::Steps` → `body` menggambar tiga panel sekaligus: `left_panel` (group +
  `variables_section`), `center_panel` (tabel langkah + `checks_bar`), `right_panel`
  (detail langkah, atau `suite_overview` bila tidak ada langkah terpilih).
- Suite kosong → `empty_state` menampilkan tutorial tiga langkah.
- Aksi yang butuh `&mut Tabular` dikumpulkan sebagai `enum Act` dan dijalankan di `apply`.
- Data per frame dari aplikasi dibaca di `snapshot` ke `struct Live`.

### Alur AI sekarang

- `jobs::start_step_gen` (tambah langkah ke suite ini) dan `jobs::start_suite_gen` (AI
  merancang suite **baru**, bisa lebih dari satu) memakai `http_tests::spawn_step_generate`
  / `spawn_generate` dengan katalog dari `jobs::project_catalogs`.
- Hasil generate diambil tab di `sync_from_app`, digabung lewat
  `http_tests::merge_generated_steps`, lalu `jobs::auto_validate` memulai validasi.
- `jobs::start_validation` → `http_test_validate::spawn_validate` menjalankan suite ke
  server, AI memperbaiki langkah gagal, maksimal `DEFAULT_ROUNDS = 3`. Hasilnya
  `ValidateOutcome { suite, run, rounds, fixed, remaining, filled_vars }`. `run` terakhir
  disimpan ke riwayat di `jobs::poll_validations`. Validasi **ditolak di Production**.
- Jadi rantai generate → validasi → run sebenarnya sudah ada. Yang belum ada: satu pintu
  masuk, satu tampilan progres, dan perpindahan otomatis ke hasil.

### Sumber kesulitan yang ditemukan

| # | Masalah | Lokasi |
|---|---|---|
| K1 | Suite kosong hanya memberi tutorial; user harus tahu harus menekan apa | `empty_state` |
| K2 | Tidak ada tempat mengisi login. Username/password/token diketik di kolom "Variables" selebar 80 px, dan user harus tahu nama variabelnya | `variables_section` |
| K3 | AI bar tersembunyi di balik toggle dan punya tiga tombol yang bedanya tidak jelas ("Add steps", "Add missing cleanup", "Design new suites") | `ai_bar` |
| K4 | Dua pintu generate: AI bar di tab dan jendela "Generate Integration Tests" | `ai_bar`, `http_repo.rs::render_test_gen` |
| K5 | Toolbar memuat 9 kontrol dalam dua baris | `toolbar`, `run_buttons`, `validation_badge`, `more_menu` |
| K6 | Tiga panel selalu tampil; panel kanan berisi "How to use" saat tidak ada yang dipilih | `body`, `suite_overview` |
| K7 | Setelah run, user tetap di tabel langkah; hasil ada di tab "Report" | `sync_from_app` |
| K8 | Laporan mendaftar langkah gagal apa adanya. Langkah yang "Not sent" tampil sejajar dengan penyebabnya, dan tidak ada keterangan apakah yang salah tes, API, atau environment | `report_failures` |
| K9 | Modal konfirmasi muncul di setiap run, termasuk run ulang di Development | `confirm_run_modal` |

---

## 3. Rancangan

### 3.1 Tampilan baru tab

`enum View` menjadi:

```rust
enum View {
    #[default]
    Start,    // form Quick test
    Results,  // sebelumnya Report
    Steps,    // editor yang ada sekarang
    History,
}
```

Aturan tampilan awal saat tab dibuka (`IntegrationTestTabState::new` dan setelah
`replace_suite`): suite tanpa langkah → `Start`; ada langkah dan ada riwayat run →
`Results`; selain itu → `Steps`.

Navigasi di toolbar (`style::render_segmented_nav`) berisi `Results`, `Steps`, `History`.
`Start` tidak ada di navigasi; dibuka lewat tombol **New test with AI** dan otomatis saat
suite kosong.

### 3.2 Form Quick test (`View::Start`)

Satu kartu selebar maksimal 640 px di tengah, tiga bagian bernomor dan satu tombol.

**1. Server** (hanya tampil, tidak diedit)

- `Project · Environment` dari `Live::project_name` / `env_name`, merah bila
  `env_production`.
- Daftar `base_var = base_url` dari `FolderCatalog`.
- Bila tidak ada katalog: pesan `jobs::NO_API_MESSAGE` dan tombol yang membuka HTTP API
  repository. Tombol utama nonaktif.
- Bila Production: tombol utama nonaktif dengan teks "Switch the project to Development or
  Staging. Tests create and delete data." (validasi memang menolak Production).

**2. Sign in**

- ComboBox "Sign-in request": kandidat dari `http_tests::detect_login_requests` (baru),
  ditambah pilihan "No sign-in needed" dan "Let AI find it".
- Field `Username` dan `Password` (password memakai `.password(true)`).
- Tombol **Check sign-in**: mengirim hanya request login di background dan menampilkan
  "Signed in. Token found at json:$.data.token" atau pesan error server.
- Penyimpanan kredensial: lihat 3.4.

**3. What to test**

- Checklist folder API (`FolderCatalog`), tiap folder bisa dibuka menjadi area endpoint
  dari `http_tests::endpoint_areas` (baru), dengan jumlah request. Default: semua dicentang.
- Radio "Depth": `Quick check` (tiap endpoint baca menjawab tanpa error, tanpa AI) dan
  `Full flows` (AI merancang alur create → read → update → delete dan kasus negatif).
  Default `Full flows` bila AI siap, selain itu `Quick check`.
- "Focus (optional)": teks bebas, sama dengan `ai_prompt` sekarang.

**Tombol**: `Generate and run` (accent). Di bawahnya satu baris kecil: "AI: {label}" atau
"AI not ready: {alasan}" dari `Live::ai_ready`.

Selama pipeline berjalan, form diganti kartu progres dengan tiga tahap dan tombol Cancel:

```
Designing tests        (Asking <AI label>, 12s)
Checking on the server (round 2 of 3, 14/18 steps pass)
Preparing results
```

Tahap diambil dari job yang sudah ada: `Live::gen_status`, `Live::validating`,
`Live::running`.

### 3.3 Pipeline Quick test

State baru di tab:

```rust
/// Pipeline Quick test yang sedang berjalan untuk suite ini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickStage { Generating, Validating, Running }

// di IntegrationTestTabState
quick: Option<QuickStage>,
quick_form: QuickForm,   // isi form yang sedang diedit (cermin QuickSetup, lihat 3.5)
login_check: Option<Result<String, String>>,
```

Urutan saat `Generate and run` ditekan (`Act::QuickStart`):

1. Simpan kredensial (3.4) dan `suite.quick` (3.5).
2. Bila login dipilih: sisipkan langkah login deterministik dari
   `http_tests::login_step` (baru) sebagai langkah Setup pertama, dengan `id = "s_login"`.
   Bila sudah ada langkah ber-id `s_login`, ganti isinya.
3. Depth `Quick check`: tambahkan langkah dari `http_tests::smoke_steps` (baru), lalu
   langsung ke langkah 5 dengan run biasa (`jobs::start_run`). Tidak butuh AI.
4. Depth `Full flows`: panggil `jobs::start_step_gen_with` (baru) dengan katalog yang sudah
   difilter menurut centang, dan instruksi yang ditambah kalimat tetap (lihat 4.3). Set
   `quick = Some(Generating)`.
5. Di `sync_from_app`, cabang `gen_results`: bila `quick` aktif, panggil
   `jobs::start_validation` **langsung** (tidak lewat `auto_validate`, sehingga pengaturan
   `skip_auto_validate` tidak mematikan pipeline) dan set `quick = Some(Validating)`. Bila
   `start_validation` gagal, tampilkan error lewat toast dan set `quick = None`.
6. Di `sync_from_app`, cabang `validate_results`: bila `quick` aktif, set `quick = None`
   dan `view = View::Results`.
7. Untuk jalur `Quick check`: saat `runs_rev` berubah dan `quick == Some(Running)`, set
   `quick = None` dan `view = View::Results`.

`Act::CancelQuick` memanggil `jobs::cancel_gen`, `jobs::cancel_validation`, dan
`jobs::stop_run` (cleanup tetap jalan), lalu `quick = None`.

### 3.4 Penyimpanan kredensial

Nama variabel tetap: `login_user` dan `login_password`. Keduanya dipakai langkah login
sebagai `{{login_user}}` dan `{{login_password}}`. `login_password` sudah dianggap rahasia
oleh `http_tests::is_sensitive_var` dan **tidak** cocok dengan `is_test_credential`, jadi
tidak akan ditimpa `fill_test_credentials`.

- **Suite milik project yang punya environment aktif**: simpan ke environment aktif project
  sebagai `project::EnvVar`. `login_user` biasa; `login_password` dengan `secret = true` dan
  nilai di `pending_secret`, lalu simpan project dengan jalur yang sama seperti dialog
  project: lihat `save_project` di `window_egui/project_ui.rs`, yang memanggil
  `project::save` lalu menulis `Project::pending_secret_writes` ke keychain. Keluarkan
  bagian itu menjadi fungsi yang bisa dipanggil tanpa `ProjectDialog` dan pakai dari sini;
  jangan menulis keychain dengan cara lain. Setelah simpan, kosongkan
  `t.projects.vars_cache`.
- **Tanpa project atau tanpa environment**: simpan ke `suite.variables` seperti perilaku
  sekarang, dan tampilkan catatan kecil di form: "Stored in the suite file. Add the suite to
  a project to keep the password in the system keychain."
- Password **tidak pernah** masuk prompt AI. Prompt hanya menyebut nama variabelnya.
- Bila penyimpanan gagal: `t.toasts.error(...)` dan pipeline tidak dimulai (aturan repo:
  jangan melaporkan simpan gagal sebagai berhasil).

### 3.5 Field tambahan pada suite

Di `HttpTestSuite` (`crates/tabular-core/src/http_tests.rs`):

```rust
/// Isian terakhir form Quick test, supaya bisa dijalankan ulang tanpa mengisi lagi.
#[serde(default, skip_serializing_if = "Option::is_none")]
pub quick: Option<QuickSetup>,
```

```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuickSetup {
    /// Id request login di katalog; `None` = tanpa login.
    #[serde(default)]
    pub login_request_id: Option<String>,
    /// Folder API yang dicentang (id). Kosong = semua.
    #[serde(default)]
    pub folders: Vec<String>,
    /// Area endpoint yang dicentang, `folder_id/area`. Kosong = semua area.
    #[serde(default)]
    pub areas: Vec<String>,
    #[serde(default)]
    pub depth: QuickDepth,
    #[serde(default)]
    pub focus: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuickDepth { Smoke, #[default] Flows }
```

`suite_fingerprint` hanya meng-hash `(steps, variables)`, jadi field ini tidak membatalkan
validasi. Jangan mengubah `suite_fingerprint`.

### 3.6 Temuan: "apa yang harus diperbaiki"

Modul headless baru `crates/tabular-core/src/http_test_findings.rs`, tanpa ketergantungan ke `window_egui`.

```rust
/// Siapa yang harus memperbaiki.
pub enum Owner { Environment, Api, Test, Unknown }

pub enum FindingKind {
    ServerUnreachable, // run.preflight_error
    NoResponse,        // StepOutcome::Error (timeout, koneksi)
    SignInFailed,      // langkah login gagal
    MissingValue,      // variabel tanpa penyedia dan tidak ada di environment
    NotAuthorized,     // 401/403 padahal langkah mengharapkan sukses
    EndpointNotFound,  // 404/405
    RequestRejected,   // 400/409/422 padahal langkah mengharapkan sukses
    ServerError,       // 5xx
    DataMismatch,      // langkah database gagal: API menjawab, datanya salah
    WrongAnswer,       // assertion lain yang gagal
    CleanupFailed,     // langkah Cleanup gagal
    DataLeftBehind,    // run.residue atau db_checks dengan baris tersisa
}

pub enum FixAction {
    RunAgain,
    CheckSignIn,
    SetVariable(String),
    FixTestWithAi,   // = Validate & fix
    FixApiCode,      // = dialog codefix
    OpenStep,
}

pub struct Finding {
    pub kind: FindingKind,
    pub owner: Owner,
    /// Langkah penyebab (id). Kosong untuk temuan tingkat run.
    pub step_id: String,
    pub step_name: String,
    /// Satu kalimat: apa yang terjadi.
    pub title: String,
    /// Bukti: status, expected vs actual, potongan body (sudah disamarkan runner).
    pub detail: String,
    /// Satu kalimat: apa yang dilakukan.
    pub advice: String,
    pub action: FixAction,
    /// Nama langkah yang tidak dikirim karena temuan ini.
    pub blocked: Vec<String>,
}

pub fn findings(suite: &HttpTestSuite, run: &TestRun) -> Vec<Finding>;
```

Aturan klasifikasi, dievaluasi berurutan untuk tiap `StepResult` dalam urutan eksekusi:

| Urutan | Kondisi | Kind | Owner | Action |
|---|---|---|---|---|
| 0 | `run.preflight_error.is_some()` (satu temuan, lalu selesai) | ServerUnreachable | Environment | RunAgain |
| 1 | `outcome() == Blocked` | tidak jadi temuan sendiri; lihat "Blocked" di bawah | | |
| 2 | `outcome() == Error` | NoResponse | Environment | RunAgain |
| 3 | langkah login (`step.id == "s_login"`, atau `is_login_request(&step.request)`) gagal | SignInFailed | Environment | CheckSignIn |
| 4 | `phase == Cleanup` dan gagal | CleanupFailed | Test | FixTestWithAi |
| 5 | `kind == DbQuery` dan gagal | DataMismatch | Api | FixApiCode |
| 6 | `status >= 500` | ServerError | Api | FixApiCode |
| 7 | `status` 401/403 dan `expects_success(step)` | NotAuthorized | Environment | CheckSignIn |
| 8 | `status` 404/405 dan `expects_success(step)` | EndpointNotFound | Test | FixTestWithAi |
| 9 | `status` 400/409/422 dan `expects_success(step)` | RequestRejected | Test | FixTestWithAi |
| 10 | selain itu, ada assertion gagal | WrongAnswer | Unknown | FixTestWithAi |

`expects_success(step)`: `true` bila langkah tidak punya assertion pada `status`, atau
assertion status-nya menerima nilai 2xx (mis. `equals 200`, `less_than 300`). Langkah uji
negatif (`equals 404`) menghasilkan `false`, sehingga jatuh ke WrongAnswer.

**Blocked**: untuk tiap hasil Blocked, cari penyebabnya dengan
`http_tests::dependencies(suite)` (mengembalikan `StepDeps { uses, provides, depends_on,
used_by }` per langkah):

- Bila `r.unresolved` berisi variabel yang tidak ada di `provides` langkah mana pun dan
  tidak ada di `suite.variables` → temuan `MissingValue` (Environment,
  `SetVariable(nama)`), satu temuan per nama variabel; langkah yang terkena masuk `blocked`.
- Bila langkah di `depends_on` punya temuan → tambahkan nama langkah ini ke `blocked`
  temuan itu.
- Selain itu (mis. `stop_on_failure`, Setup gagal) → tambahkan ke `blocked` temuan pertama.

Setelah semua langkah: bila `run.residue` tidak kosong atau ada `db_checks` dengan baris
tersisa → satu temuan `DataLeftBehind` (Test, OpenStep) yang mendaftar itemnya.

Urutan keluaran: `Environment`, lalu `Api`, lalu `Test`, lalu `Unknown`; di dalam tiap
kelompok menurut urutan eksekusi. Alasannya: masalah environment biasanya menjadi penyebab
kegagalan lain.

Teks `title` dan `advice` berbahasa Inggris dan ditulis untuk orang yang tidak tahu istilah
tes. Contoh:

| Kind | title | advice |
|---|---|---|
| ServerError | `Create purchase order: the server failed (HTTP 500)` | `This is a bug in the API. Let AI propose a code fix, or check the server log.` |
| RequestRejected | `Create vendor: the server rejected the request (HTTP 422)` | `The test sends data the API does not accept. Let AI fix the test from the server's answer.` |
| MissingValue | `{{db_main}} has no value` | `Set it in the project environment, then run again.` |
| DataMismatch | `Stock balance: the API answered, but the database holds a different value` | `Expected 120, found 100. This is likely a bug in the API.` |

### 3.7 Tampilan Results

`report_view` disusun ulang (isi bagian lama tidak dibuang):

1. **Kartu ringkasan** (`report_summary` yang ada): verdict, kalimat `run_sentence`, lalu
   tombol **Run again**, **Export**, **Open full report**.
2. **What to fix** (baru, fungsi `findings_section`): satu kartu per `Finding`. Isi kartu:
   chip owner (`Environment` / `API bug` / `Test` / `Check`), `title`, `detail` (font
   monospace kecil), `advice`, tombol tindakan menurut `FixAction`, dan bila `blocked` tidak
   kosong satu baris yang bisa dibuka: "3 step(s) were not sent because of this".
   Bila tidak ada temuan: kartu hijau "Everything passed. Test data was cleaned up."
3. **Details** (`egui::CollapsingHeader`, tertutup secara default) berisi bagian yang sudah
   ada: `report_metrics`, `report_steps`, `report_groups`, `report_cleanup`, cakupan
   endpoint, dan "Unstable steps".

`report_failures` dihapus setelah `findings_section` menggantikannya. Pemetaan tombol:

| FixAction | Yang dilakukan |
|---|---|
| RunAgain | `st.confirm_run = Some(Vec::new())` (melewati 3.9) |
| CheckSignIn | `st.view = View::Start` |
| SetVariable(n) | buka `variables_window` (3.8) dengan fokus pada baris `n` |
| FixTestWithAi | `Act::Validate` |
| FixApiCode | `st.codefix_dialog = Some((vec![step_id], String::new()))` |
| OpenStep | `st.selected = Some(step_id); st.view = View::Steps` |

Tombol gabungan di atas daftar, bila ada temuan yang cocok:
"Fix N test problem(s) with AI" (`Act::Validate`) dan "Fix N API bug(s) with AI" (dialog
codefix dengan id semua temuan ber-owner `Api`).

### 3.8 Penyederhanaan toolbar dan editor

**Toolbar** (`toolbar`):

- Baris 1: ikon, ComboBox suite, label `project · env`, navigasi di kanan. Field "Suite
  name" di samping ComboBox **dipindah** ke menu More sebagai "Rename suite…" (membuka
  field satu baris di dalam menu).
- Baris 2 kiri: tombol **Run** (accent) dan **New test with AI** (membuka `View::Start`).
- Baris 2 kanan: `validation_badge` (hanya label status, tanpa tombol) dan menu **More**.
- Menu More (`more_menu`) berisi: Validate and fix with AI, Add steps with AI (membuka
  `ai_bar`), Variables…, Auto-order cleanup steps, Stop after first failure, Pass criterion,
  Copy report as Markdown, Rename suite…, Duplicate this suite, Delete suite….
- Di ComboBox suite, tambahkan "Design new suites with AI…" (`Act::GenSuite`), menggantikan
  tombol "Design new suites" di `ai_bar`.

**AI bar** (`ai_bar`): tinggal kolom teks, tombol **Add steps**, dan checkbox auto-validate.
"Add missing cleanup" dipindah ke `checks_bar` sebagai tombol kontekstual yang muncul saat
lint memuat peringatan yang diawali `Creates data`.

**Editor** (`body`):

- Panel kanan hanya digambar bila ada langkah terpilih. Tanpa langkah terpilih, tabel
  mengambil lebar penuh. `suite_overview` dihapus; field deskripsi suite pindah ke bagian
  Details di Results, daftar "How to use" dibuang (digantikan form Start).
- Panel kiri bisa dilipat dengan tombol di kepala tabel. Field baru
  `left_open: Option<bool>` di state tab; `None` berarti otomatis: terbuka bila
  `suite.group_names().len() > 1`.
- `variables_section` dipindah dari panel kiri ke jendela baru `variables_window`
  (`egui::Window`, lebar 520): kolom nama 160 px, nilai mengisi sisa, penanda "from
  environment", dan tombol hapus. Dibuka dari menu More dan dari tindakan `SetVariable`.

**Suite kosong di editor** (`empty_state`): ganti tutorial dengan dua tombol saja:
"New test with AI" (ke `View::Start`) dan "Add a request" (picker yang ada).

### 3.9 Konfirmasi run

Fungsi baru `needs_run_confirmation(st, live, groups) -> bool` di `integration_test_ui.rs`.
Modal `confirm_run_modal` hanya muncul bila salah satu benar:

- `live.env_production`;
- ada lint `Error` dalam cakupan run;
- ada langkah pembuat data tanpa cleanup (`leaks > 0`);
- suite belum pernah dijalankan (`st.history.is_empty()`).

Selain itu, `Act::Run` langsung dikirim. Konfirmasi Production dan checkbox "I understand"
tidak berubah. Perhitungan `errors` dan `leaks` sudah ada di `confirm_run_modal`; pindahkan
ke fungsi bersama supaya tidak dihitung dua kali dengan cara berbeda.

### 3.10 Pindah ke hasil setelah run

Di `sync_from_app`, saat `runs_rev` berubah dan run terbaru milik suite ini baru selesai:
bila `st.selected.is_none()` atau `st.quick.is_some()`, set `st.view = View::Results`. Bila
user sedang mengedit satu langkah (ada yang terpilih), tetap di Steps supaya siklus
edit → run → lihat hasil langkah tidak terganggu.

---

## 4. Fungsi baru (headless)

Semua di bawah ini harus punya unit test inline `#[cfg(test)]` dan tidak boleh memakai
`&mut Tabular`.

### 4.1 `crates/tabular-core/src/http_tests.rs`: deteksi login

```rust
pub struct LoginCandidate {
    pub request_id: String,
    pub folder_id: String,
    pub label: String,        // "POST /auth/login — Login"
    pub user_key: Option<String>,
    pub pass_key: Option<String>,
    pub score: u8,
}

/// Request yang kemungkinan besar adalah login, skor tertinggi lebih dulu.
pub fn detect_login_requests(catalogs: &[FolderCatalog]) -> Vec<LoginCandidate>;

/// `true` bila request terlihat seperti login (dipakai `http_test_findings`).
pub fn is_login_request(req: &SavedRequest) -> bool;
```

Heuristik skor: method POST (+2); path memuat `login`, `signin`, `sign-in`, `auth`,
`token`, `session` (+3); body contoh JSON punya kunci password (`password`, `pass`, `pwd`,
`kata_sandi`) (+3); punya kunci user (`username`, `user`, `email`, `login`, `phone`) (+1).
Kandidat = skor ≥ 5. Path diambil dari `r.route` atau
`http_collection::extract_endpoint_url(&r.url)`, sama seperti `catalog_text`.

```rust
/// Langkah Setup "Sign in": body contoh dengan nilai user/password diganti
/// `{{login_user}}` / `{{login_password}}`, extract token ke `{{token}}`.
pub fn login_step(req: &SavedRequest, c: &LoginCandidate, token_target: Option<&str>)
    -> HttpTestStep;

/// Lokasi token di respons login: `json:$.…` atau `cookie:<nama>`.
pub fn find_token_target(resp: &HttpClientResponse) -> Option<String>;
```

- `login_step`: `id = "s_login"`, `phase = Setup`, assertion `status less_than 300`,
  extract `token` dari `token_target`. Bila body bukan JSON, kembalikan langkah dengan body
  asli dan biarkan validasi AI memperbaikinya.
- `find_token_target`: telusuri JSON respons (kedalaman maksimal 4) mencari kunci
  `access_token`, `accessToken`, `token`, `jwt`, `id_token` berisi string; bila tidak ada,
  cari cookie di `Set-Cookie` yang namanya lolos `is_sensitive_var`. Pakai `json_lookup` /
  `read_target` yang ada untuk memverifikasi target yang dikembalikan.

### 4.2 `crates/tabular-core/src/http_tests.rs`: area endpoint dan smoke test

```rust
pub struct EndpointArea {
    pub key: String,          // "folder_id/area"
    pub name: String,         // "purchase-orders"
    pub request_ids: Vec<String>,
}

/// Kelompokkan request satu folder menurut segmen path pertama yang bermakna
/// (melewati awalan bersama seperti `/api/v1` dan segmen parameter).
pub fn endpoint_areas(catalog: &FolderCatalog) -> Vec<EndpointArea>;

/// Saring katalog menurut centang form. Kosong = semua.
pub fn filter_catalogs(catalogs: &[FolderCatalog], folders: &[String], areas: &[String])
    -> Vec<FolderCatalog>;

/// Langkah "Quick check" tanpa AI: satu langkah Test per request GET yang
/// URL-nya tidak punya parameter path kosong, assertion `status less_than 400`.
pub fn smoke_steps(catalogs: &[FolderCatalog], with_login: bool) -> Vec<HttpTestStep>;
```

`smoke_steps`: URL memakai `{{base_var}}` dari katalog (jangan host tetap); `group` = nama
area; auth bearer `{{token}}` bila `with_login`; `request_id` diisi. Request dengan segmen
`{id}`, `:id`, atau `{{…}}` yang tidak punya nilai dilewati. Fungsi ini tidak membuat data,
jadi tidak butuh cleanup.

### 4.3 `src/window_egui/integration_test_jobs.rs`

```rust
/// Seperti `start_step_gen`, tetapi dengan katalog yang sudah disaring.
pub fn start_step_gen_with(
    t: &mut Tabular,
    suite: &HttpTestSuite,
    catalogs: Vec<http_tests::FolderCatalog>,
    instructions: String,
    mode: StepGenMode,
) -> Result<(), String>;
```

`start_step_gen` yang ada menjadi pembungkus tipis yang memanggil fungsi ini dengan
`project_catalogs(t, suite)`.

Kalimat tetap yang ditambahkan ke instruksi saat login dipilih:

> A sign-in step with id `s_login` already exists and provides `{{token}}`. Do not add
> another login step. Use auth `bearer` with `{{token}}` on protected endpoints. The
> account is `{{login_user}}`; never write its password.

```rust
/// Kirim hanya request login di background. Hasil diambil tab lewat
/// `IntegrationTestUi::login_results`.
pub fn start_login_check(t: &mut Tabular, suite: &HttpTestSuite, step: HttpTestStep)
    -> Result<(), String>;
```

- Field baru di `IntegrationTestUi`:
  `login_checks: HashMap<String, LoginCheckJob>` dan
  `login_results: HashMap<String, Result<String, String>>`.
- Jalankan di thread seperti job lain di file ini; jangan memanggil jaringan dari jalur
  render. Di dalam thread: `http_tests::initial_vars_with`, `http_tests::run_step` dengan
  pengirim yang sama yang dipakai runner, lalu `find_token_target`.
- Ditolak di Production dengan pesan yang sama seperti validasi.
- Polling ditambahkan ke `tick`.

### 4.4 `crates/tabular-core/src/http_test_findings.rs` (baru)

Isi sesuai 3.6. Daftarkan di `src/lib.rs` di samping `http_test_report`.

### 4.5 Laporan, CLI, MCP

- `http_test_report::to_markdown`: tambah bagian `## What to fix` tepat setelah ringkasan,
  satu butir per temuan: `**[API bug]** title: advice`, lalu sub-butir untuk `detail` dan
  daftar langkah `blocked`. `to_html` mengubah keluaran `to_markdown` baris demi baris dan
  hanya mengenal judul, tabel, dan daftar; jangan pakai blok kode berpagar. Buka laporan
  HTML untuk memeriksa hasilnya.
- `http_test_report::to_json`: tambah array `findings`.
- `http_test_cli.rs::run_suite`: setelah ringkasan, cetak `What to fix:` dan daftar yang
  sama dalam teks biasa.
- `agent/test_tools.rs::get_test_run`: tambah field `findings: Vec<FindingInfo>` di
  `TestRunDetail` (`owner`, `kind`, `step_id`, `title`, `detail`, `advice`, `blocked`).
  Perbarui deskripsi tool dan `docs/MCP.md`.
- JUnit XML tidak diubah.

---

## 5. Urutan pengerjaan

Tiap fase harus lolos `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`,
dan `cargo test` sebelum lanjut. Tiap fase bisa di-commit sendiri dan aplikasi tetap
berfungsi di antaranya.

### Fase 1: Temuan (headless)

1. Buat `crates/tabular-core/src/http_test_findings.rs` (3.6, 4.4) dengan unit test untuk tiap baris tabel
   klasifikasi, pengelompokan Blocked, `MissingValue`, dan urutan keluaran.
2. Tambah `http_tests::is_login_request` (dibutuhkan aturan 3).
3. Sambungkan ke `to_markdown`, `to_json`, CLI, dan MCP (4.5). Perbarui tes laporan yang ada.

Selesai bila: `tabular test run <suite>` mencetak "What to fix", dan `get_test_run`
mengembalikan `findings`.

### Fase 2: Tampilan Results

1. Ubah `View::Report` menjadi `View::Results` dan susun ulang `report_view` (3.7).
2. Tulis `findings_section`; hapus `report_failures`.
3. Terapkan 3.10 (pindah ke Results setelah run).
4. Pindahkan field deskripsi suite ke Details.

Selesai bila: setelah run yang gagal, Results menampilkan kartu temuan dengan tombol yang
berfungsi, dan langkah Blocked tidak lagi tampil sebagai kartu terpisah.

### Fase 3: Toolbar, editor, konfirmasi

1. Toolbar dan menu More (3.8).
2. `ai_bar` dirampingkan; "Add missing cleanup" pindah ke `checks_bar`.
3. Panel kanan kondisional, panel kiri bisa dilipat, `variables_window`.
4. `needs_run_confirmation` (3.9).

Selesai bila: semua aksi yang dulu ada masih bisa dicapai (cek daftar `enum Act`), dan run
ulang di Development tanpa masalah lint tidak memunculkan modal.

### Fase 4: Form Quick test dengan AI

1. `QuickSetup`, `QuickDepth`, field `quick` di suite (3.5).
2. `detect_login_requests`, `login_step`, `find_token_target`, `endpoint_areas`,
   `filter_catalogs` (4.1, 4.2) beserta tes.
3. `start_step_gen_with`, `start_login_check` (4.3).
4. Penyimpanan kredensial (3.4).
5. `View::Start`, form, kartu progres, `QuickStage`, `Act::QuickStart`,
   `Act::CancelQuick`, perubahan `sync_from_app` (3.2, 3.3).
6. `empty_state` baru dan aturan tampilan awal (3.1).

Selesai bila: pada project dengan katalog API dan AI aktif, suite kosong → isi login →
`Generate and run` berakhir di Results tanpa klik lain.

### Fase 5: Quick check tanpa AI

1. `smoke_steps` beserta tes.
2. Jalur `QuickDepth::Smoke` di pipeline (3.3 langkah 3 dan 7).

Selesai bila: tanpa backend AI, `Generate and run` dengan depth Quick check menghasilkan
laporan.

### Fase 6: Satu pintu generate

1. Menu "Generate Integration Tests (AI)…" pada folder di `http_repo.rs` membuka tab suite
   project dengan `View::Start` dan folder itu sudah dicentang. Fungsi baru
   `integration_test_ui::open_quick_start(t: &mut Tabular, folder_ids: &[String])`.
2. Hapus jendela `render_test_gen` dan state `test_gen` di `http_repo.rs` setelah tidak ada
   pemanggil. Bila masih dipakai jalur lain, biarkan dan catat di PR.

### Fase 7: Dokumen

1. `docs/HTTP_API_REPOSITORY.md`, bagian "Integration tests": tambah subbagian "Quick test"
   dan "What to fix", perbarui "Generating steps with AI" dan "Report and validation
   evidence".
2. ADR baru `docs/adr/0012-integration-test-quick-mode.md` (Bahasa Indonesia, format ADR
   0006): keputusan bagian 1, klasifikasi temuan, penyimpanan kredensial, konfirmasi run.
3. `AGENTS.md`: tambah `crates/tabular-core/src/http_test_findings.rs` pada baris "Integration testing".
4. `docs/MCP.md`: field `findings` pada `get_test_run`.

---

## 6. Aturan repo yang wajib diikuti

Dari `AGENTS.md`; pelanggaran menggagalkan CI atau review.

- Komentar dan doc comment **Bahasa Indonesia**; teks UI **Inggris**
  (`tests/ui_english_strings.rs`).
- Ikon hanya dari `egui_icons::icons::ICON_*`, bukan emoji atau glyph Unicode
  (`tests/ui_glyph_coverage.rs`). Jalankan `cargo test --test ui_glyph_coverage` setelah
  menambah teks UI.
- Tidak ada panggilan jaringan atau database dari jalur render. Pola job: lihat
  `integration_test_jobs.rs` sendiri (`RunJob`, `poll_runs`, `tick`).
- Kode headless menerima data biasa, tidak pernah `&mut Tabular`. Modul di `crates/tabular-core/src/agent/`
  dan `crates/tabular-core/src/http_test_*.rs` tidak boleh bergantung pada `window_egui`.
- Jangan melaporkan simpan yang gagal sebagai berhasil; pakai `t.toasts.error`.
- Jangan `unwrap()` di jalur I/O atau jaringan.
- Log dengan tag: `log::info!("[INTEGRATION_TEST] ...")`.
- `cargo fmt` memformat seluruh crate; format file yang diubah saja dengan `rustfmt <file>`
  bila ada perubahan orang lain yang belum di-commit.
- `RichText::monospace()` tidak berefek di aplikasi ini; pakai
  `.family(egui::FontFamily::Monospace)` seperti kode yang ada.
- Field state tab di `IntegrationTestTabState` bersifat privat modul. Bila form Start dan
  Results dipisah ke file baru (`integration_test_quick.rs`, `integration_test_results.rs`,
  disarankan karena `integration_test_ui.rs` sudah 4962 baris), ubah field yang dibutuhkan
  menjadi `pub(super)`.

---

## 7. Risiko

| Risiko | Tingkat | Mitigasi |
|---|---|---|
| Heuristik login salah menebak request | Sedang | User memilih sendiri di ComboBox; ada "Check sign-in" sebelum generate; pilihan "Let AI find it" memakai perilaku lama |
| Klasifikasi temuan salah menyalahkan (tes vs API) | Sedang | Kasus ragu masuk `WrongAnswer`/`Unknown`; kedua tindakan AI tetap tersedia untuk semua temuan lewat tombol gabungan dan menu More |
| Password tersimpan polos saat suite tanpa project | Sedang | Sama dengan perilaku sekarang, tetapi form menampilkan catatan eksplisit dan menyarankan project |
| Mengurangi modal konfirmasi membuat run tidak sengaja | Rendah | Production, lint error, data tanpa cleanup, dan run pertama tetap dikonfirmasi; cleanup tetap terjamin |
| Fitur lama "hilang" karena dipindah | Sedang | Fase 3 punya kriteria selesai: setiap varian `enum Act` masih punya pemicu di UI |
| `integration_test_ui.rs` makin besar | Rendah | Kode baru di file terpisah (bagian 6) |
| Tes `ui_english_strings` / `ui_glyph_coverage` gagal | Rendah | Jalankan di tiap fase |

---

## 8. Kriteria selesai keseluruhan

- [ ] Suite kosong menampilkan form Quick test, bukan tutorial.
- [ ] Login diisi di form; password masuk keychain bila suite milik project.
- [ ] `Generate and run` berakhir di Results tanpa klik tambahan (jalur AI dan tanpa AI).
- [ ] Results dibuka dengan "What to fix"; tiap temuan punya owner, saran, dan tombol.
- [ ] Langkah Blocked dikelompokkan di bawah penyebabnya.
- [ ] Laporan Markdown/HTML/JSON, CLI, dan MCP memuat temuan yang sama.
- [ ] Editor lama utuh; semua aksi lama masih bisa dicapai.
- [ ] Run ulang di non-Production tanpa masalah tidak meminta konfirmasi.
- [ ] `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features collab -- -D warnings`, `cargo fmt --all --check`, `cargo test` lolos.
- [ ] Dokumen dan ADR 0012 diperbarui.
