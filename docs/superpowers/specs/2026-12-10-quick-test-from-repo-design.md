# Desain: Business Flows dari repository untuk Quick test

Tanggal: 2026-12-10 · Status: disetujui pemilik produk (percakapan 2026-12-10), belum dikerjakan.
Rencana implementasi: `docs/superpowers/plans/2026-12-10-quick-test-from-repo.md`.

## Maksud

Quick test (ADR 0012) sudah memberi satu form dan satu tombol, tetapi form itu memakai
bahasa URL dan nama variabel. Penggunanya programmer: yang berpengalaman malas mengisi,
yang junior belum hafal endpoint aplikasinya dan tidak bisa menilai apakah isian itu benar.

Tabular sudah bisa membaca repository git secara read-only dan bertanya ke AI (fitur
Generate Endpoints dan flow card diagram). Fitur ini memakai jalur yang sama: AI membaca
repository project, menemukan **alur bisnis lintas endpoint** ("buat vendor → buat PO →
submit → approve"), server, dan cara login, lalu Tabular **mengecek sendiri** server dan
login sebelum meminta user mengonfirmasi. Alur yang ditemukan disimpan **milik project**,
bukan milik satu suite, supaya menjadi tempat junior mempelajari proses bisnis aplikasi
dan nanti bisa dipakai diagram, AI chat, dan MCP.

## Tujuan

1. Dari form Quick test kosong, satu tombol **Read the repository** menghasilkan kartu
   usulan dalam bahasa biasa: ringkasan aplikasi, server (sudah dicek), cara login (sudah
   dicoba bila password tersimpan), dan daftar alur bercentang.
2. URL tetap tampil (bahasa kerja programmer), tetapi **selalu ditemani penjelasan dan
   asal-usulnya**: tujuan request, file konfigurasi/kode sumbernya, dan "apa yang terjadi di
   dalam" endpoint (dari flow card diagram bila ada).
3. Konfirmasi user bermakna: yang dikonfirmasi sudah diverifikasi Tabular (server menjawab,
   login berhasil), bukan tebakan AI.
4. Satu tombol apa pun kondisi project: bila belum ada endpoint, Tabular mencari endpoint
   di repository dulu (fitur yang ada), lalu melanjutkan ke usulan.
5. Hasil run dilaporkan **per alur** (lulus / gagal di langkah mana) di samping "What to
   fix" yang sudah ada.
6. **Business flows dibagikan ke tim** lewat sync project (keputusan user 2026-12-10):
   senior membaca repo sekali, anggota tim yang menerima project yang dibagikan melihat
   alur yang sama di Quick test-nya.

## Bukan tujuan (tahap ini)

- Menampilkan business flows di kanvas diagram, di konteks AI chat, atau sebagai tool MCP.
  Penyimpanan per project disiapkan untuk itu; tampilannya menyusul (tahap 2).
- Mengubah runner, validasi, cleanup, atau format laporan selain penambahan bagian per alur.
- Export All / restore: tidak memuat project sama sekali saat ini, jadi business flows juga
  tidak ditambahkan ke sana.
- Penggabungan per alur saat dua anggota tim membaca repo bersamaan (seluruh set: yang
  terbaru menang).
- Otomasi browser.

## Anti-tujuan

- AI mengarang URL atau endpoint: usulan hanya boleh menunjuk request yang ada di katalog.
- Password atau secret masuk prompt AI, jawaban AI, file business flows, atau log.
- Nilai environment project ditimpa oleh nilai dari repository.
- Tes dijalankan ke Production.

## Batasan

- Semua aturan `AGENTS.md`: headless tanpa `window_egui`, komentar Bahasa Indonesia, UI
  English, ikon `ICON_*`, tanpa jaringan di render path, simpan gagal tidak dilaporkan
  berhasil, satu runtime tokio.
- Membaca repository memakai `repo_scan::{choose_source, resolve_repo, ai_workspace,
  ask_ai}`; agent yang tidak bisa dibatasi read-only bekerja di salinan privat.
- Fitur membutuhkan project (repo diambil dari folder API project atau `Project::repo_url`).
  Suite tanpa project: tombol nonaktif dengan alasan.

## Pendekatan yang dipertimbangkan

**A. Alur disimpan di dalam suite Quick test saja.** Paling kecil. Ditolak: alur hilang
bersama suite, tidak terlihat dari diagram/AI chat/MCP, bertentangan dengan tujuan belajar.

**B. Business flows milik project** (`<data dir>/business_flows/<project id>.json`), Quick
test memilih alur yang dites. **Dipilih.** Lebih besar, tetapi pengetahuan tentang aplikasi
tersimpan sekali dan bisa dipakai banyak fitur. Dikerjakan bertahap: tahap 1 = simpan +
Quick test + sync ke tim; tahap 2 = diagram, AI chat, MCP.

**C. Memperluas flow card diagram** (satu card per endpoint) menjadi lintas endpoint.
Ditolak: flow card menjelaskan isi satu request (auth → validate → insert tabel) dan
dianimasikan di kanvas; menggabungkan dua tingkat abstraksi membuat keduanya kabur.
Business flow justru *merujuk* ke flow card untuk "apa yang terjadi di dalam".

## Keputusan rancangan

1. **Model** (`src/business_flows.rs`, headless): `BusinessFlowSet` per project berisi
   `summary`, `servers`, `login`, `flows: Vec<BusinessFlow>`, metadata (`repo_key`,
   `generated_at`, `backend`, `partial`). `BusinessFlow { id: "bf_<n>", title, why,
   steps: Vec<FlowRequest { request_id, method, path, purpose }> }`. Penyimpanan JSON
   atomik mengikuti pola `data_checks.rs` (`load_set_in`/`save_set_in`).
2. **Pembacaan repository** (`src/http_test_repo_plan.rs`): job background menghasilkan
   `BusinessFlowSet` usulan. AI menerima katalog endpoint (id, method, path, deskripsi, lokasi
   kode) dan membaca repo sendiri (Claude Code/Gemini) atau cuplikan (README, `.env.example`,
   compose, seeder, daftar route). Id yang tidak ada di katalog dibuang; alur tanpa id valid
   dibuang; tidak ada alur tersisa = error terbaca.
3. **Pengecekan sebelum konfirmasi**, di thread job yang sama setelah AI menjawab:
   - server: GET ke base URL usulan (atau nilai environment bila sudah ada), hasil
     `Reachable(status)` / `Unreachable(pesan)`;
   - login: bila password tersimpan (keychain/suite), `probe_login` dengan request login
     usulan; hasil `SignedIn(token target)` / `Failed(pesan)` / `NotChecked(alasan)`.
   Kartu menandai setiap baris ✓/✗ dengan alasannya. Pengecekan menolak Production.
4. **Kartu usulan** menggantikan bagian 1–3 form sampai diterima/dibuang. Setiap URL punya
   baris penjelasan (`weak`): sumber (`from .env.example (PORT=8080)`), tujuan request,
   lokasi kode. Alur bisa dibuka untuk melihat urutan request-nya; tiap request punya
   "what happens inside" dari `FlowCard` diagram dengan `request_id` yang sama (dibaca dari
   file diagram cache lewat `repo_links::load_diagram_files`), bila ada.
   Tombol: **Use this and run**, **Use without running**, **Discard**.
5. **Menerima usulan**: `BusinessFlowSet` disimpan ke store project (alur yang tidak
   dicentang tetap disimpan, hanya tidak dipilih); `QuickSetup` diisi: `login_request_id`,
   `folders`, `depth = Flows`, dan field baru `flow_ids: Vec<String>` (`serde(default)`);
   username dari usulan mengisi field user bila kosong; base URL mengisi `suite.variables`
   hanya bila environment belum punya variabelnya. Password tetap diketik user.
6. **Generate langkah**: katalog dibatasi ke request alur terpilih + login; instruksi AI
   mendaftar alur beserta urutan request dan meminta **satu group per alur dengan nama =
   judul alur**. Pipeline login → generate → validasi → hasil tidak berubah.
7. **Form setelah menerima**: bagian 3 menampilkan daftar alur project (checkbox, judul,
   bisa dibuka menjadi request + penjelasan), folder/area tetap ada di bawahnya sebagai
   mode lanjutan. Tombol **Read the repository again** memperbarui alur (alur lama diganti,
   pilihan user dipertahankan bila judul sama).
8. **Hasil per alur**: Results menampilkan kartu "Flows" di atas "What to fix": per alur
   `passed` / `failed at <langkah>` / `not run`, dipetakan lewat `StepResult.group` ==
   judul alur. Bila suite tidak punya group alur, kartu tidak tampil.
9. **Katalog kosong tapi repo ada**: tombol yang sama memulai
   `RepoAction::AutoDocumentEndpoints` untuk folder ber-repo pertama, tab menyimpan tanda
   `pending_repo_plan`; begitu katalog terisi, pembacaan repo dimulai otomatis.
10. **Menu bar**: Project > "Quick Test from Repository (AI)" membuka form project aktif dan
    menekan tombolnya.

Keputusan tambahan setelah pemeriksaan pembangun (keputusan penulis desain, bukan user):

11. **Id alur stabil.** Saat "Read again", alur baru dengan judul sama (dibandingkan tanpa
    huruf besar/kecil dan spasi tepi) mewarisi id alur lama; alur baru mendapat id di atas
    nomor terbesar yang pernah dipakai. Judul kembar dalam satu usulan diberi akhiran
    " (2)", " (3)". `QuickSetup.flow_ids` yang tidak lagi ada di set dibuang saat dimuat.
12. **Pemetaan hasil per alur memakai `group == judul alur`** (tahap 1). Agar tidak menumpuk,
    sebelum generate langkah untuk alur terpilih, langkah lama yang group-nya sama dengan judul
    alur itu dihapus (beserta cleanup-nya). Langkah login `s_login` dan langkah di luar alur
    tidak disentuh. Tidak ada field baru di `HttpTestStep`.
13. **Satu aturan base URL.** URL efektif untuk pengecekan *dan* untuk run, berurutan:
    variabel environment project → variabel suite yang sudah ada → usulan AI → origin katalog
    (`FolderCatalog::base_url`, asal request tersimpan). Usulan AI hanya menulis
    `suite.variables` bila environment dan suite belum punya variabelnya. Kartu menulis asal
    nilai yang dipakai: "from the project environment", "from the suite", "from .env.example",
    atau "from the saved requests". Yang dicek selalu sama dengan yang akan dijalankan.
14. **K9 menunggu job selesai.** Bila katalog sudah berisi request, tombol langsung membaca
    repo. Bila kosong, tab menunggu job `AutoDocumentEndpoints` folder itu selesai (bukan
    sekadar katalog tidak kosong), lalu memulai pembacaan; bila job gagal, pesannya tampil di
    `plan_error`.

Keputusan setelah user memilih sync ke tim:

15. **Langkah alur dirujuk lewat method + path, bukan hanya id.** Id `SavedRequest` berbeda
    di tiap komputer (request hasil pull memakai id server, `sync_http_requests.rs`
    `unpack_remote_request_with`). `FlowRequest` menyimpan `request_id` (petunjuk lokal),
    `method`, dan `path`; di setiap komputer langkah di-resolve ke request lokal: id sama
    lebih dulu, lalu `repo_endpoints::saved_request_key(req) == route_key(method, path)`.
    Langkah yang tidak ketemu tampil "Not in your API requests yet" dan tidak ikut
    generate; alur tanpa satu pun langkah ter-resolve tidak bisa dicentang.
16. **Sync menumpang payload project** (`sync::sync_projects::SharedProject`, field baru
    `business_flows: Option<BusinessFlowSet>` dengan `serde(default)`), dienkripsi kunci
    yang sama (AccountKey atau Team key). Pertimbangan: satu jalur enkripsi dan izin yang
    sudah ada, tanpa endpoint server baru.
17. **Penggabungan business flows terpisah dari project.** `BusinessFlowSet.updated_at`
    (detik Unix) dinaikkan setiap set disimpan dari "Use this…". Saat pull, set remote
    menggantikan set lokal bila `updated_at`-nya lebih besar, **terlepas** dari hasil
    `merge_action` project (yang hanya melihat `Project::updated_at`). Push sudah terpicu
    karena checksum payload berubah. `checksum` tidak mengabaikan `business_flows`.
18. **Akses baca-saja** (`Project::is_read_only`): anggota tetap bisa membaca repo dan
    menerima usulan untuk dirinya; set disimpan lokal dan kartu memberi catatan "This
    project is shared read-only. Your flows stay on this computer and are replaced when the
    owner updates them." Push melewati project baca-saja seperti sekarang.
19. **Isi yang dibagikan** hanya yang ada di `BusinessFlowSet`: judul, tujuan, method/path,
    sumber, petunjuk username dari seeder. Tidak ada password, token, hasil pengecekan
    server/login (itu milik mesin masing-masing), atau pilihan centang (milik suite).

## Yang diserahkan ke pembangun

- Teks prompt persis (asal memuat aturan di anti-tujuan dan format JSON yang dites).
- Tata letak detail kartu (asal teks UI persis seperti di rencana dan ikon `ICON_*`).
- Batas panjang teks dan jumlah alur (rencana memberi nilai awal).
- Cara mendeteksi file seeder/fixture di berbagai framework.

## Tahap 2 (di luar rencana ini, dicatat agar store-nya siap)

- Kanvas diagram: panel "Business flows" yang menyorot flow card tiap langkah.
- `agent::context`: bundel konteks AI chat menyertakan alur yang menyentuh tabel yang
  ditanya.
- MCP: `list_business_flows(project_id)`.
- Penggabungan per alur (bukan seluruh set) bila banyak anggota tim mengedit.
