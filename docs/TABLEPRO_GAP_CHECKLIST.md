# Checklist Gap Fitur: Tabular vs TablePro

Tanggal: 2026-09-29 · Tabular 1.1.3 · TablePro 0.76.1 (28 Sep 2026)

Sumber TablePro: https://tablepro.app, https://docs.tablepro.app (indeks `llms.txt`, changelog),
https://github.com/TableProApp/TablePro. Sisi Tabular diverifikasi dari README, `docs/`, dan
pencarian kode `src/` (bukan uji runtime).

## Cara pakai

- Centang `[x]` fitur yang ingin diterapkan. Fitur yang tidak dicentang dilewati.
- Kolom **P** = prioritas usulan (1 = paling berdampak). **Usaha**: S (< 2 hari), M (2-5 hari),
  L (1-2 minggu), XL (> 2 minggu).
- **Status**: Belum = tidak ada jejak di kode; Sebagian = ada tapi lebih sempit dari TablePro.
- Bagian **Pilihan saya** di bawah untuk catatan urutan atau batasan tambahan.

---

## A. Keamanan eksekusi

- [x] **A1. Safe Mode per koneksi** · P1 · M · Sebagian
  Status 2026-12-17: ada di `crates/tabular-core/src/connection_safety.rs` dengan tiga mode (Standard, Confirm all
  writes, Read-only); Confirm all writes default untuk koneksi Production. Klasifikasi sama dengan
  agent MCP. Belum: level Silent/Alert Full TablePro dan konfirmasi ketik "I understand".
- [ ] **A2. Execution log lokal hash-chained** · P4 · S · Sebagian
  Tabular baru mencatat query agent di history. Tambah digest per operasi (backup, drop, kill).
- [ ] **A3. Managed Safe Mode via configuration profile (fleet)** · P5 · S · Sebagian
  Status 2026-12-17: fondasi kebijakan terkelola (MDM/plist/policy.json) ada di
  `crates/tabular-base/src/managed_policy.rs`; belum ada kunci yang memaksa mode Safety per koneksi.
  Baca file kebijakan dari `TABULAR_DATA_DIR` atau MDM; nilai per koneksi tidak bisa diturunkan.

## B. Data grid & hasil query

Status 2026-09-29: diterapkan di `src/data_table/grid_{model,prefs,state,ui}.rs` + kait di
`render_data.rs`, `spreadsheet.rs`. Belum diuji manual terhadap database sungguhan.

- [x] **B1. Change tracking + review SQL sebelum simpan** · P1 · M · Selesai
  Sel diubah ditandai kuning (tooltip nilai asli), baris baru hijau, baris hapus merah + coret.
  ⌘S / "Review & Save" membuka dialog SQL; Discard/Esc membatalkan. SQL yang ditampilkan adalah
  SQL yang dieksekusi (nilai di-escape inline, bukan bind parameter). Mode manual commit: dialog
  memberi peringatan bahwa simpan grid berjalan di koneksi terpisah (ADR 0001).
- [x] **B2. Undo/redo di grid** · P2 · S · Selesai
  ⌘Z / ⌘⇧Z saat grid fokus, tombol di action bar. Commit sukses mengosongkan riwayat.
- [x] **B3. Data Rewind / Restore Previous Values setelah commit** · P3 · M · Selesai (sesi)
  Riwayat commit per sesi (maks 50) + SQL pembalik yang direview sebelum dijalankan. Insert dengan
  kunci auto-generated tidak bisa dibalik (dicatat di catatan entri).
- [x] **B4. Find in results + Search All Rows (server-side)** · P1 · S · Selesai
- [x] **B5. Filter by cell (context menu)** · P2 · S · Selesai
- [x] **B6. Saved filters per tabel** · P3 · S · Selesai
  Tabel `grid_table_prefs` di `connections.db`; filter bertanda default diterapkan saat tabel dibuka.
- [x] **B7. Highlight rules (warna baris/sel berdasar nilai)** · P2 · M · Selesai
- [x] **B8. Invisible characters indicator** · P4 · S · Selesai
- [x] **B9. Hide column + Jump to Column (fuzzy)** · P3 · S · Selesai
  Hide per tab (sesi); Jump ⌘J dengan tipe + posisi.
- [x] **B10. Row as JSON dengan FK drilling (5 level)** · P3 · M · Selesai
  Butuh FK di cache (`foreign_key_cache`).
- [x] **B11. FK value picker saat mengedit kolom FK** · P3 · M · Selesai
  Lewat klik kanan sel FK -> "Pick from ...".
- [x] **B12. Default value menu saat insert** · P4 · S · Selesai
  NULL, '', DEFAULT, NOW(), UUID v4 (dibuat klien). Baris baru default ke DEFAULT.
- [ ] **B13. Column reorder (drag)** · P4 · M · Sebagian
  Drag header mengubah urutan tampilan (per tab, sesi). Urutan fisik: MySQL/MariaDB lewat
  `MODIFY COLUMN ... AFTER` dengan review. PostgreSQL/SQLite/SQL Server (rebuild tabel) tidak
  dikerjakan karena risiko kehilangan constraint/trigger/FK.

## C. Chart & visualisasi

- [x] **C1. Result charts (bar, line, area, scatter)** · P1 · M · Selesai
  Tab "Chart" di bar paginasi hasil, `egui_plot`; pilih X/Y (multi seri), agregasi
  None/Sum/Avg/Count/Min/Max, deteksi kolom numerik/tanggal/teks. `src/result_chart.rs`.
- [x] **C2. EXPLAIN bar chart (self cost, time, rows)** · P3 · S · Selesai
  View "Metrics" di profiler; klik bar membuka node di graph. `src/query_profiler_view/compare_view.rs`.
- [x] **C3. EXPLAIN Compare (diff dengan run sebelumnya, pin plan)** · P3 · M · Selesai
  Tabel `explain_plan_history` di `connections.db` per (koneksi, fingerprint query), 20 plan
  tak di-pin per query; view "Compare" dengan delta cost/time/rows per node dan deteksi
  perubahan bentuk plan. `crates/tabular-core/src/query_profiler/{compare,history}.rs`.
- [x] **C4. Map view untuk kolom geometry/PostGIS** · P5 · L · Selesai
  Tab "Map" muncul bila ada kolom geometry (EWKB PostGIS, WKB MySQL, WKT/EWKT, GeoJSON);
  `walkers` + basemap OpenStreetMap (bisa dimatikan, cache di `TABULAR_DATA_DIR/tile_cache`),
  SRID 3857 dikonversi, SRID proyeksi lain digambar planar. `src/geo_map/`.
  Belum: geometry native SQL Server (format biner CLR), pakai `.STAsText()`.

## D. Editor SQL

- [x] **D1. Named result tabs dari komentar leading** · P2 · S · Selesai
  Status 2026-12-29: judul tab dari komentar baris pertama di jalur tab aktif dan tab latar; strip tab (`window_egui/result_tabs.rs`) memakai judulnya.
  `-- Total per bulan` di atas statement jadi judul tab hasil.
- [x] **D2. Result chooser di status bar + Pin/Close result** · P2 · S · Selesai
  Status 2026-12-29: Pin (bertahan saat run ulang), Close, Close Others, Copy SQL, tooltip baris/waktu/SQL di strip tab hasil.
- [x] **D3. Run split-button: Run All / Run Without Limit / Stop** · P2 · S · Selesai
  Status 2026-12-29: klik kanan Run (dan menu Database): Run Statement at Cursor, Run All, Run Without Row Limit (1.000.000 baris); Run menjadi Stop saat query berjalan.
- [x] **D4. Statement navigation (Ctrl+Cmd+Left/Right) + run-and-advance** · P2 · S · Selesai (`next_statement`, `prev_statement`, `run_and_advance` di `src/keymap.rs`)
  Memakai `crates/tabular-core/src/query_tools/statement_parser.rs`.
- [x] **D5. Code folding (statement, CTE, subquery, BEGIN)** · P3 · L · Selesai (+ bookmark baris)
  Region dari `src/editor_folding.rs` (statement, BEGIN/CASE/IF … END, kurung ≥ 3 baris, komentar); baris tersembunyi dikempiskan di layouter (`window_egui/editor_folds_ui.rs`); bookmark di `src/editor_bookmarks.rs`; disimpan per tab di sesi.
- [ ] **D6. Vim mode** · P4 · XL · Belum
  Normal/Insert/Visual/Visual Line/Replace/Command, motions, text objects, register, marks, macro.
- [x] **D7. Query parameters sebagai prepared statement** · P4 · M · Selesai
  Status 2026-12-29: sudah bind native di PostgreSQL/MySQL/SQLite/SQL Server (ADR 0021); literal hanya untuk tab manual-commit dan skrip `GO`. Catatan di bawah adalah riwayat.
  `crates/tabular-core/src/query_params.rs` (2026-11-14): placeholder `:nama`/`$1`/`?` dipindai di luar string,
  komentar, cast `::`, dollar-quote, dan operator jsonb `?|`/`?&`; tiap kemunculan diganti per
  posisi dengan literal ter-escape per dialek (pilihan tipe Auto/Text/Number/NULL/SQL expression).
  Mode keamanan koneksi kini menilai SQL final setelah substitusi (dulu konfirmasi "unsafe DML"
  melewati dialog parameter dan mengirim placeholder mentah). Belum: bind param native per driver.
- [x] **D8. SQL Files: buka .sql eksternal sebagai tab dengan deteksi perubahan luar** · P3 · S · Selesai
  Status 2026-12-29: `window_egui/sql_file_watch.rs` memeriksa mtime tiap 5 detik/saat fokus kembali; reload otomatis atau banner Reload/Keep Mine.
- [ ] **D9. Row cap dinamis (default 10.000, maks 500.000) + stop fetch dini** · P3 · S · Sebagian
  `max_result_rows` ada; tambah UI per tab dan early termination stream.

## E. Tab, window, navigasi

- [x] **E1. Recent tabs (Ctrl+Tab) + reopen closed tab** · P2 · S · Selesai (sesi)
  `editor::{reopen_closed_tab, cycle_tab, switch_to_previous_tab}`: riwayat 20 tab query tertutup
  (isi editor, koneksi, database, file), Cmd+Alt+T, Cmd+Alt+←/→, Ctrl+Tab (Control fisik juga di
  macOS). Riwayat tidak disimpan antar sesi.
- [ ] **E2. Multi-window (drag tab keluar jadi window baru)** · P3 · L · Belum
  egui viewports; state `Tabular` harus bisa dibagi per viewport.
- [x] **E3. Split panes editor/hasil vertikal/horizontal** · P3 · M · Selesai (split view, `src/window_egui/split_view.rs`)
- [ ] **E4. Tab rows (multi-baris tab strip)** · P4 · S · Belum
- [x] **E5. Favorites: star database/tabel, pin di sidebar** · P2 · S · Selesai (tabel/view)
  `crates/tabular-core/src/favorites.rs` → `<data dir>/favorites.json`; menu konteks tabel/view, bagian "Favorites" di
  atas pohon koneksi, klik membuka data lewat jalur Quick Open. Database belum bisa di-star.
- [ ] **E6. Recent connections + clear** · P3 · S · Belum
- [ ] **E7. Focus navigation antar pane via keyboard (View > Focus)** · P4 · S · Belum
- [ ] **E8. What's New window setelah update** · P4 · S · Belum
- [ ] **E9. Contextual tips (Open Quickly, preview tab)** · P5 · S · Belum

## F. Koneksi, tunnel, kredensial

- [x] **F1. Credential profiles (username/password reusable)** · P1 · M · Selesai (Wave 3H)
  Tabel baru di `connections.db` (`src/sidebar_database.rs`), secret tetap di `crates/tabular-core/src/secrets.rs`.
- [x] **F2. SSH profiles reusable** · P1 · S · Selesai (Wave 3H)
  Bergantung F1 untuk pola penyimpanan.
- [ ] **F3. Import koneksi dari klien lain** · P1 · M · Sebagian
  DBeaver selesai (`crates/tabular-core/src/connection_import/`, Database > Import Connections from DBeaver…):
  PostgreSQL/MySQL/SQLite/SQL Server/MongoDB/Redis + SSH tunnel, koneksi yang sama dipakai ulang,
  password tidak diimpor. DataGrip dan TablePlus juga selesai (Wave 3H). Belum: Sequel Ace,
  Beekeeper, Navicat.
  TablePlus (Keychain), Sequel Ace, DBeaver (`data-sources.json`), DataGrip, Beekeeper (`app.db`),
  Navicat `.ncx`. Password mungkin tidak bisa diambil tanpa entitlement; minta isi ulang.
- [ ] **F4. Scan `.env` / `DATABASE_URL` / project folder jadi koneksi** · P2 · S · Belum
  Bisa memakai `crates/tabular-core/src/repo_scan.rs`.
- [ ] **F5. SOCKS5 proxy dengan remote DNS** · P3 · M · Belum
- [x] **F6. Tunnel Command (kubectl port-forward, AWS SSM, custom)** · P3 · M · Selesai
  Status 2026-12-29: `crates/tabular-core/src/tunnel_command.rs`, field Tunnel command dengan `{port}` di form koneksi.
  Tambah transport di `crates/tabular-core/src/ssh_tunnel.rs`.
- [x] **F7. Cloudflare Tunnel (cloudflared access)** · P4 · S · Selesai (lewat Tunnel command)
- [x] **F8. Cloud SQL Auth Proxy** · P4 · S · Selesai (lewat Tunnel command)
- [ ] **F9. AWS IAM auth untuk RDS/Aurora + import instance dari AWS** · P3 · M · Sebagian
  Status 2026-12-29: token IAM lewat Password command profil kredensial (`aws rds generate-db-auth-token`). Belum: import instance dari AWS.
- [x] **F10. Resolusi kredensial eksternal: 1Password, HashiCorp Vault, AWS Secrets Manager, shell command** · P3 · M · Selesai
  Status 2026-12-29: Password command di profil kredensial (`crates/tabular-core/src/credential_command.rs`).
  Sekarang OS keychain + encrypted file.
- [ ] **F11. Identity file + SSH agent IdentitiesOnly, TOTP prompt** · P4 · S · Sebagian
- [x] **F12. Connection URL paste (postgres://..., mysql://...) di form koneksi** · P2 · S · Selesai
  Field "Connection URL" memakai `deeplink::parse_dsn` (JDBC, `mongodb+srv`, `sslmode`), password
  tampil sebagai `****`, dan teks yang sedang diketik tidak ditimpa tiap frame.
- [ ] **F13. Check connection (ping) opsional saat dipakai** · P4 · S · Belum
- [ ] **F14. Transport activity (throughput SSH/SOCKS di toolbar)** · P5 · S · Belum
- [ ] **F15. Redis Sentinel mode** · P3 · S · Belum
  Standalone + cluster sudah ada.
- [ ] **F16. SQLite over SSH (remote file) + load extension saat connect** · P4 · M · Belum

## G. Skema & objek database

Fondasi bersama: `crates/tabular-core/src/schema_objects/` (builder SQL murni `sql.rs`, query katalog `catalog.rs`,
eksekutor headless `exec.rs` yang menjalankan SQL di database tertentu; PostgreSQL memakai pool
sementara lewat konfigurasi koneksi sehingga SSH/TLS tetap berlaku). GUI: antrean aksi +
dialog pratinjau SQL di `src/window_egui/schema_actions.rs`, item menu di `schema_menus.rs`.
Semua perubahan menampilkan SQL dulu (Execute / Open in Editor).

- [x] **G1. Structure editor lengkap: FK, trigger, check constraint, generated column, DDL** · P2 · L · Selesai
  Tab Foreign Keys, Checks, Triggers, Generated, DDL di Structure (`src/data_table/structure_objects.rs`):
  daftar + drop, form tambah FK (ON DELETE/UPDATE), check, kolom generated; trigger lewat template
  per engine. SQLite: FK/check tidak bisa ditambah ke tabel yang ada (pesan jelas, lihat DDL).
- [x] **G2. Rename tabel/database/schema dari sidebar** · P2 · S · Selesai
  Tabel, view, materialized view, database (PG `ALTER DATABASE`, MsSQL `MODIFY NAME`, MySQL skrip
  pindah tabel ke database baru), schema PG (Manage Schemas). SQLite: tabel saja.
- [x] **G3. Edit comment tabel/kolom** · P3 · S · Selesai
  Comment tabel/view dari sidebar (MySQL, PG, MsSQL `MS_Description`), prefill comment saat ini.
  Comment kolom sudah ada di Edit Column (Structure).
- [x] **G4. User-defined types (enum, composite, domain, range) di sidebar + inline edit** · P3 · M · Selesai
  Folder "Types" per database PG (tanpa tipe milik extension); klik = DDL; "Edit Type…": tambah/rename
  nilai enum, atribut composite, default/NOT NULL/check domain, rename, drop.
- [x] **G5. Materialized view: sidebar, DDL, refresh (concurrently)** · P3 · S · Selesai
  Folder "Materialized Views" PG: View Data, definisi + index, Refresh (CONCURRENTLY / WITH NO DATA),
  rename, drop.
- [x] **G6. Partition bounds + row count di sidebar** · P4 · S · Selesai
  Folder Partitions diambil live saat dibuka: PG `pg_inherits` + `relpartbound` + `reltuples`,
  MySQL `information_schema.PARTITIONS`, MsSQL `sys.partitions` + range values.
- [x] **G7. Toggle system databases/schemas** · P4 · S · Selesai
  Preferences → Session & Diagnostics, atau klik kanan folder Databases. Default: disembunyikan
  (termasuk master/model/msdb/tempdb MsSQL yang dulu selalu tampil di akhir daftar).
- [x] **G8. Table operations: maintenance (VACUUM/ANALYZE/OPTIMIZE), view management** · P3 · S · Selesai
  Maintenance per tabel dan per database (PG VACUUM/ANALYZE/REINDEX, MySQL OPTIMIZE/ANALYZE/CHECK/
  REPAIR, SQLite VACUUM/ANALYZE/REINDEX/integrity_check, MsSQL statistics/index rebuild/DBCC);
  output server ditampilkan di dialog. View: definisi, export, rename, comment, drop.
- [x] **G9. PostgreSQL schema create/edit dengan ownership & privileges** · P4 · S · Selesai
  Create Schema (owner + grant USAGE/CREATE) dan Manage Schemas (owner, rename, grant, revoke, drop
  CASCADE) dari menu database.
- [x] **G10. Routine source viewer + export untuk semua engine** · P4 · S · Selesai
  Procedure/function/trigger/event/view/matview/type: klik membuka source di tab, menu "Export
  Source to File…". PG kini punya folder Functions, Procedures, Triggers. SQLite: trigger & view.
- [x] **G11. SQL Server: GO batch separator, PRINT output, per-result tabs** · P3 · M · Sebagian
  `GO` / `GO n` (di luar string/komentar) memecah script per batch; setiap result set dalam satu
  batch mendapat tab hasil sendiri. PRINT (2026-11-14): `connection/server_messages.rs` memasang
  subscriber `tracing` yang menangkap event Info `mssql-client` dan `RAISE NOTICE` PostgreSQL per
  job (task-local), tampil sebagai hasil "Severity/Message" atau tab "Messages". Belum diuji
  melawan SQL Server/PostgreSQL sungguhan.

## H. Import, export, transfer

Status 2026-10-02: logika headless di `crates/tabular-core/src/data_transfer/` (format, encoding, enkripsi, pembaca
file, transfer, compare, ekspor objek, Data Files), GUI di `src/window_egui/transfer_ui.rs`,
`transfer_dialogs.rs`, `transfer_compare_ui.rs`; panduan pengguna di `docs/DATA_TRANSFER.md`.
Diverifikasi dengan unit test (termasuk transfer, compare, ekspor objek, dan Data Files di atas
SQLite), clippy, dan screenshot tiap dialog dengan workspace Data Files. Belum diuji melawan
server MySQL/PostgreSQL/SQL Server sungguhan (query katalog, DDL, transfer lintas engine), belum
dijalankan dengan binary `mongodump`/`sqlpackage`, dan belum di-build untuk iOS.

- [x] **H1. Data Files: buka CSV/TSV/JSON/XLSX/Parquet/compressed sebagai tabel tanpa import** · P1 · L · Selesai (workspace SQLite)
  "Open Data File" (menu Settings, palet perintah, atau drop file ke jendela) memuat file ke
  `data_files.sqlite` di data dir dan membukanya sebagai tabel koneksi "Data Files"; tipe kolom
  diinferensi, satu tabel per file/sheet, JOIN antar file lewat editor. Juga NDJSON, ODS,
  `.gz`/`.zip`/`.zst`, dan `.enc`. Menyimpang dari rencana DataFusion: SQLite bawaan dipakai
  supaya tidak menambah engine kedua dan ratusan crate (keputusan 2 `docs/NOTEBOOK_PLAN.md`
  masih DRAFT). Konsekuensi: file disalin saat dibuka (bukan query langsung ke file) dan dibaca
  seluruhnya ke memori. Parquet dibaca lewat crate `parquet` tanpa Arrow.
- [x] **H2. Export file: Markdown, HTML, XML, NDJSON, Parquet native** · P2 · S · Selesai
  "Export with Options..." di menu grid: CSV, TSV, JSON, NDJSON, Markdown, HTML, XML, XLSX,
  Parquet (Snappy, tanpa plugin Wasm), SQL INSERT. `crates/tabular-core/src/data_transfer/formats.rs`.
- [x] **H3. Encrypted export (AES-256-GCM)** · P3 · S · Selesai
  Passphrase -> Argon2id (`vault_crypto::derive_kek`) -> AES-256-GCM, file `.enc` dengan header
  terautentikasi. Berlaku untuk ekspor hasil dan ekspor objek; "Decrypt Exported File..." dan
  pembaca Data Files/impor membukanya kembali.
- [x] **H4. Import JSON dan XLSX (perluas CSV wizard)** · P2 · M · Selesai
  Wizard impor menerima JSON, NDJSON, XLSX/XLS/ODS (pilih sheet), Parquet, juga terkompresi dan
  terenkripsi; format dan delimiter dideteksi.
- [x] **H5. Export encoding picker + BOM; import UTF-16/Windows-1252** · P4 · S · Selesai
  Ekspor: UTF-8, UTF-16 LE/BE, Windows-1252 + BOM; karakter di luar Windows-1252 ditulis `?` dan
  jumlahnya dilaporkan. Impor: deteksi otomatis (BOM, UTF-16 tanpa BOM, Windows-1252) atau pilih
  manual.
- [x] **H6. Max INSERT size untuk SQL export; index di post-data** · P4 · S · Selesai
  Batas ukuran (KB) dan baris per statement di ekspor hasil dan ekspor objek; index sekunder dan
  foreign key ditulis setelah data (MySQL: dipisah dari `SHOW CREATE TABLE` menjadi
  `ALTER TABLE ... ADD`).
- [x] **H7. Export any object (view, routine, trigger, type, privilege) dalam pohon** · P3 · M · Selesai
  "Export Objects as SQL..." (menu tabel/database): pohon bercentang per jenis (type, table, view,
  materialized view, function, procedure, trigger, event, privilege). Batasan: DDL tabel SQL
  Server hanya kolom + primary key; nilai sequence PostgreSQL tidak diekspor.
- [x] **H8. Transfer To: salin baris langsung antar koneksi terbuka** · P2 · M · Selesai
  "Transfer To..." (menu tabel/database): pilih tabel, filter WHERE, batas baris, kosongkan
  tujuan, buat tabel bila belum ada, progres + log, bisa dihentikan. Bukan satu transaksi.
- [x] **H9. Copy To lintas engine dengan aproksimasi tipe** · P3 · L · Selesai (lewat Transfer Tables)
  Tipe dipetakan lewat tipe logis (`crates/tabular-core/src/data_transfer/types.rs`). Hanya kolom + primary key yang
  dibuat; default, auto-increment, index, dan foreign key tidak dibawa. `dialog_copy_database`
  (dump/restore) tetap satu engine.
- [x] **H10. Backup/restore: mongodump, sqlpackage (MSSQL)** · P3 · M · Selesai (belum diuji dengan tool asli)
  MongoDB: arsip `.archive(.gz)`, password lewat file config sementara (0600). SQL Server:
  `.bacpac` / `.dacpac`; password terpaksa lewat argumen proses. Menu backup/restore kini muncul
  di node database MongoDB.
- [x] **H11. Data Compare & Sync (per tabel, filter, row limit, highlight, apply script)** · P3 · L · Selesai
  "Compare Data..." : cocokkan baris per kunci (primary key atau kolom pilihan), filter, batas
  baris, abaikan kolom, toleransi format antar engine; selisih berwarna; skrip sinkronisasi
  (insert/update/delete) dibuka di editor, disalin, atau dijalankan dengan konfirmasi.
  Mendukung mode **Structure**: perbandingan definisi kolom (kolom hilang di tiap sisi, beda tipe,
  nullability, primary key) untuk satu tabel maupun database ("All tables"), normalisasi tipe
  lintas engine, skrip sinkronisasi DDL (ADD/DROP/ALTER COLUMN, CREATE TABLE untuk tabel hilang)
  dengan peringatan dan opsi konfirmasi Apply.
- [x] **H12. Saved comparisons (pasangan endpoint + opsi)** · P4 · S · Selesai
  Tabel `data_compare_saved` di `connections.db` (lokal, tidak ikut sync).

## I. Query history, insight, monitoring

Status 2026-09-30: diverifikasi dengan unit test + clippy; belum diuji manual terhadap server
sungguhan maupun notifikasi OS di tiap platform.

- [x] **I1. Query Insights: most-run, slowest, increasingly slow** · P2 · M · Selesai
  Tabel `query_stats` di `connections.db` (satu baris per run, retensi 30 hari / 50.000 baris),
  fingerprint dari SQL ternormalisasi (literal jadi `?`). Jendela "Query Insights" (menu
  Settings atau palet perintah): Most Run, Slowest (avg/p95/max), Getting Slower (median paruh
  baru >= 1.5x dan +20 ms, minimal 6 run), filter koneksi/rentang/teks, Open/Copy, Clear.
  `crates/tabular-core/src/query_stats.rs`, `src/window_egui/query_stats_ui.rs`.
- [x] **I2. Table load history 7 hari + query time breakdown (server/first row/transfer)** · P3 · S · Selesai
  Halaman browse tabel dicatat sebagai `table_load`; tab "Table Loads" + jendela riwayat 7 hari
  (bar per hari, daftar load dengan breakdown). Breakdown tunggu koneksi / server sampai baris
  pertama / transfer / proses klien lewat probe task-local (`crates/tabular-core/src/connection/timing.rs`), tampil
  di badge ⏱ bar hasil. Hanya statement yang mengembalikan baris di PostgreSQL, MySQL, SQLite;
  SQL Server, MongoDB, Redis, plugin: durasi total saja.
- [x] **I3. Server dashboard: metrik real-time (QPS, koneksi, buffer) + slow query** · P3 · M · Selesai
  Tab "Dashboard" di DBA monitor (juga "DBA: Server Dashboard" di palet): statements/s, koneksi
  vs max, running, buffer cache hit %, network in/out (MySQL), grafik 5 menit, slow statement
  (refresh 30 dtk). PostgreSQL (`pg_stat_database`, `pg_stat_statements` bila terpasang), MySQL
  (`SHOW GLOBAL STATUS`, performance_schema digest), SQL Server (`dm_os_performance_counters`,
  `dm_exec_query_stats`). `crates/tabular-core/src/server_metrics.rs`.
- [x] **I4. Notifikasi OS untuk operasi panjang dengan threshold** · P3 · S · Selesai
  Preferences > Query Execution: toggle + ambang (default 10 dtk). Dikirim hanya bila jendela
  tidak fokus. macOS `osascript`, Linux `notify-send`, Windows toast PowerShell; tanpa
  dependensi baru. `crates/tabular-base/src/os_notify.rs`. Cakupan: job query (tiap statement dalam batch dinilai
  sendiri); backup/export belum.

## J. Saved queries & kolaborasi

- [ ] **J1. Version history saved query** · P2 · M · Belum
  Simpan revisi di `connections.db` atau sebagai file `.sql.N`.
- [ ] **J2. Git integration untuk folder query** · P3 · M · Belum
- [ ] **J3. Linked folders (folder .sql eksternal tampil di sidebar, watch perubahan)** · P2 · S · Belum
- [ ] **J4. Global folders lintas koneksi** · P4 · S · Sebagian
- [ ] **J5. Environment variables di query/koneksi (`{{var}}` per environment)** · P3 · M · Belum
  HTTP client mungkin sudah punya pola env; unifikasi.
- [ ] **J6. Team Catalog / Team Library (koneksi & query bersama)** · P4 · M · Sebagian
  Teams + vault E2E sudah ada; tambah katalog terkurasi.

## K. AI & MCP

Status 2026-09-30: K1–K4 dan K11 diverifikasi dengan unit test, clippy, dan smoke test stdio
`tabular mcp` terhadap data dir sementara berisi koneksi SQLite (tool, resources, prompts,
subscribe, allowlist, blocked, alur persetujuan disetujui/ditolak lewat antrean). Dialog GUI
persetujuan dan jendela Agent Access belum diklik manual; PostgreSQL/MySQL/SQL Server belum
diuji melawan server sungguhan; elicitation belum dicoba dengan klien yang mendukungnya.

- [x] **K1. MCP permission level Ask / Edit / Agent per koneksi** · P1 · M · Selesai
  Level Blocked / Read only (default) / Ask / Edit / Agent per koneksi (tabel
  `agent_connection_access`, lokal). Tool `execute_statement`; statement berisiko (tanpa WHERE,
  DROP/TRUNCATE, apa pun di Production, admin) selalu minta persetujuan. Persetujuan lewat
  dialog GUI (antrean `agent_approvals`, dipantau tiap detik, notifikasi OS), fallback
  elicitation MCP bila GUI tidak berjalan, kedaluwarsa 3 menit. Classifier kini menolak
  SELECT yang memanggil fungsi ber-efek samping (`pg_terminate_backend`, `nextval`, `dblink`,
  `load_extension`, ...). `crates/tabular-core/src/agent/{access,ops,mcp}.rs`, `src/window_egui/agent_access_ui.rs`.
- [ ] **K2. MCP scoped token + pairing PKCE + revocation + activity log** · P2 · L · Sebagian
  Activity log selesai: setiap tool/resource/prompt dicatat (klien, koneksi, jenis statement,
  hasil, durasi; statement sebagai SHA-256), retensi 90 hari, tab Activity Log + Clear.
  Token/pairing/revocation tidak dikerjakan karena transport masih stdio saja (tanpa endpoint
  HTTP/SSE, token tidak punya arti).
- [x] **K3. MCP resources (connections, schema, tables, history) + prompts (8 template) + subscriptions** · P2 · M · Selesai
  8 resource `tabular://` (7 template), 8 prompt dirender dari skema live, subscription
  `schema` (legacy `resources/subscribe` dan `subscriptions/listen`) dengan sidik cache tiap
  20 dtk + `resources/list_changed`. `crates/tabular-core/src/agent/mcp_resources.rs`.
- [x] **K4. Per-connection allowlist untuk klien MCP + "Forget"** · P3 · S · Selesai
  Klien dicatat dari `clientInfo.name` (`agent_clients`); allowlist per koneksi (All / pilih
  klien); Forget menghapus klien dari daftar dan semua allowlist. Nama klien tidak
  terverifikasi, jadi ini pagar kenyamanan, bukan batas keamanan (didokumentasikan).
- [x] **K5. Outside MCP servers: AI chat memanggil MCP eksternal dengan allowlist** · P3 · L · Selesai (stdio)
  Settings → AI Assistant → MCP Servers: tambah/edit/hapus server stdio (command, args, env; env rahasia
  ke secret store), "Test / List tools", allowlist per tool (default mati) + "Ask first" (default nyala).
  Chat HTTP API mengirim tool native OpenAI/Anthropic/Gemini (`<server>__<tool>`), kartu Approve/Deny,
  hasil 20 KB, timeout 60 s, maks 8 ronde. `ai_tool_calling`, `outside_mcp`, `outside_mcp_client`,
  `ai_tool_chat`, `window_egui/ai_mcp_ui.rs`. Client rmcp diuji terhadap `tabular mcp` (list + call);
  loop tool calling ke provider sungguhan dan kartu approval di GUI belum diuji manual. HTTP/SSE MCP belum.
- [x] **K6. Agent Mode: satu sesi AI kelola window + session history** · P3 · L · Selesai (history)
  Live edit tab sudah ada. Riwayat sesi: tombol History di header panel AI (buka, rename, hapus,
  Clear all), simpan otomatis tiap giliran selesai, id sesi CLI native ikut dipulihkan, maks 200 sesi,
  tabel lokal `ai_chat_sessions` (`crates/tabular-core/src/ai_chat_history.rs`, `window_egui/ai_history_ui.rs`). Storage diuji
  dengan SQLite in-memory; UI dan resume CLI setelah reopen belum diuji manual.
- [x] **K7. Inline ghost-text suggestions di editor** · P2 · M · Selesai
  Preferences → AI Assistant → "Inline AI suggestions" (default mati). Debounce 600 ms, satu
  request berjalan, respons basi dibuang; Tab terima, Cmd/Ctrl+→ per kata, Esc tutup. Hanya
  provider HTTP (bukan CLI agent). Baris pertama digambar inline, sisanya "+N lines".
  `src/editor_ghost.rs`. Render dan tombol belum diuji manual.
- [x] **K8. Review with AI (dari editor bar / context menu)** · P3 · S · Selesai
  Tombol di floating bar editor + context menu editor; `ai_query_fix::review_prompt`, `editor::ai_review_sql`.
- [x] **K9. Fix failed query sebagai diff** · P3 · S · Selesai
  Tombol "Fix with AI" di kartu error & toast error; diff baris LCS di `src/window_egui/ai_fix.rs`.
- [x] **K10. Provider tambahan: Gemini API, xAI, OpenRouter, Ollama, llama.cpp, MLX** · P3 · S · Selesai
  Gemini native (`generateContent`), sisanya OpenAI-compatible; provider lokal tanpa API key.
- [ ] **K11. Perluasan MCP tools ke 40+ (write/DDL terkontrol, backup, kill, dsb.)** · P3 · L · Sebagian
  16 → 25 tool: `execute_statement` (write/DDL terkontrol K1), `cancel_query` (selalu
  persetujuan), `list_running_queries`, `list_tables`, `describe_table`, `get_table_ddl`,
  `sample_rows`, `count_rows`, `get_agent_permissions`. Belum: backup/restore, export,
  user/role management, dan tool lain untuk mencapai 40+.

## L. Engine database baru

Keputusan 2026-09-29 (`docs/adr/0002-engine-driver-plugins.md`): engine yang sudah ada
(PostgreSQL, MySQL, SQLite, SQL Server, MongoDB, Redis) tetap builtin. Engine baru dibuat
sebagai plugin lewat trait `EngineDriver`: Wasm untuk engine HTTP, sidecar (proses terpisah)
untuk protokol biner/native. L2/L3 cukup preset di atas driver builtin. DuckDB lewat sidecar
sehingga tidak bentrok dengan `libsqlite3-sys` 0.37.

- [x] **L1. ClickHouse (HTTP interface)** · P2 · M · Selesai (plugin Wasm)
  `plugins/examples/clickhouse`; hasil di-parse host (JSONCompact), cancel lewat `KILL QUERY`.
  Diuji melawan server HTTP tiruan, belum melawan ClickHouse sungguhan.
- [x] **L2. MariaDB/TiDB/OceanBase/Databend sebagai tipe koneksi di atas driver MySQL** · P3 · S · Selesai (preset)
  Preset di form koneksi (`crates/tabular-core/src/driver_api/presets.rs`): mengisi tipe builtin + port.
- [ ] **L3. Redshift/CockroachDB/PGlite/Turso sebagai tipe di atas driver PostgreSQL/SQLite** · P3 · S · Sebagian
  Preset Redshift, CockroachDB, YugabyteDB, TimescaleDB ada. PGlite/Turso belum (Turso = L14, plugin).
- [ ] **L4. Cassandra / ScyllaDB (CQL)** · P3 · L · Belum
- [ ] **L5. Elasticsearch (REST, Query DSL console)** · P3 · M · Belum
- [x] **L6. DuckDB (embedded)** · P3 · L · Selesai (plugin sidecar)
  `plugins/examples/duckdb-sidecar`: proses terpisah, jadi tidak bentrok dengan `libsqlite3-sys`.
- [ ] **L7. Oracle Database** · P4 · XL · Belum · butuh Instant Client / native protocol
- [ ] **L8. Snowflake** · P4 · L · Belum
- [ ] **L9. Google BigQuery** · P4 · L · Belum
- [ ] **L10. Amazon DynamoDB (PartiQL)** · P4 · L · Belum
- [ ] **L11. Kafka (topic browser, consumer lag, produce)** · P4 · L · Belum
- [ ] **L12. etcd** · P5 · M · Belum
- [ ] **L13. SurrealDB** · P5 · M · Belum
- [ ] **L14. libSQL / Turso remote** · P4 · M · Belum
- [ ] **L15. Cloudflare D1 / R2 SQL** · P5 · M · Belum
- [ ] **L16. Trino** · P5 · M · Belum
- [ ] **L17. Teradata, SAP HANA, Dameng DM8, Spanner, Typesense, Weaviate, Beancount** · P5 · XL · Belum
- [ ] **L18. Driver plugin API di Wasm runtime + plugin registry** · P3 · XL · Sebagian
  API `tabular-driver-v1` (Wasm + sidecar), SDK `plugins/sdk`, install dari folder, enable/disable,
  persetujuan sidecar per SHA-256 (`crates/tabular-core/src/driver_api/`). Registry publik bertanda tangan belum.
  Memungkinkan komunitas menambah engine tanpa rebuild.
- [ ] **L19. MongoDB: mongosh JS shell, Extended JSON editor, nested filters, field rename di Structure** · P3 · L · Sebagian

## M. Platform, integrasi OS, lain-lain

Status 2026-09-29: dokumentasi pengguna/admin di `docs/PLATFORM_INTEGRATION.md`. Diverifikasi
dengan unit test + `cargo check`/clippy; alur OS (Apple Event, Handoff, Touch ID, registry
Windows, xdg, iPad Split View) belum diuji manual di perangkat/bundle yang ditandatangani.

- [x] **M1. URL scheme `tabular://` (open connection, run query, import)** · P3 · M · Selesai
  `crates/tabular-core/src/deeplink.rs` (parser + DSN), `crates/tabular-core/src/single_instance.rs` (teruskan ke instance berjalan,
  loopback + token), Apple Event di `crates/tabular-core/src/platform_macos.rs`, GUI di
  `src/window_egui/platform_ui.rs`. `run=1` selalu lewat dialog konfirmasi. Registrasi:
  Info.plist (Xcode + cargo-bundle), `tabular.desktop`/Flatpak, WiX.
- [x] **M2. CLI opener `tabular open <url>` + integrasi ddev** · P3 · S · Selesai
  `tabular open`, `tabular connections [--json]` (`crates/tabular-core/src/agent/cli.rs`), host command ddev di
  `integrations/ddev/`.
- [x] **M3. Raycast extension** · P5 · M · Selesai (belum dipublikasi)
  `integrations/raycast/` (type-check + lint lulus; belum dicoba di Raycast; `author` masih
  placeholder).
- [x] **M4. AppleScript dictionary** · P5 · L · Selesai · macOS only
  `apple/macos/Tabular.sdef` (open deep link / open connection / new query / connection names),
  ditangani via NSAppleEventManager.
- [ ] **M5. iOS Shortcuts + Handoff** · P5 · L · Sebagian · Apple only
  Handoff kirim (macOS) + terima (macOS & iOS) dan skema URL iOS untuk aksi Shortcuts "Open URLs".
  Belum: App Intents native (butuh target Swift di proyek iOS).
- [ ] **M6. Localization (KO, TR, VI, ZH, ID)** · P3 · L · Sebagian
  Infrastruktur `crates/tabular-core/src/i18n/` (tr/trf, pemilih bahasa, fallback font CJK sistem, tes placeholder).
  Diterjemahkan: navigasi Preferences, Updates, Privacy, bahasa, sidebar, notifikasi update,
  deep link, environment, Touch ID. Sisa UI masih English; adopsi bertahap per layar.
- [x] **M7. Touch ID / biometrik untuk membuka vault** · P4 · S · Selesai · macOS only
  LocalAuthentication; passphrase di Keychain (tanpa ACL biometrik, lihat catatan keamanan di
  docs). Windows Hello belum.
- [x] **M8. Background update download + deferred install** · P4 · S · Selesai
  Toggle unduh otomatis, "Install when quitting", "Skip This Version".
- [x] **M9. Managed updates via configuration profile** · P5 · S · Selesai
  `crates/tabular-base/src/managed_policy.rs`: plist MDM (`id.tabular.database`), JSON sistem, `TABULAR_POLICY_FILE`.
  Juga mengunci bahasa & kategori jaringan; fondasi untuk A3.
- [x] **M10. Connection colors di tab/toolbar per environment** · P3 · S · Selesai
  `crates/tabular-core/src/connection_env.rs`; menu konteks koneksi > Environment, strip di tab, badge di toolbar,
  tebakan dari nama. Disimpan lokal (tidak ikut sync).
- [ ] **M11. iPad layout side-by-side stabil** · P3 · L · Sebagian
  Layout sempit < 700pt: sidebar & panel AI otomatis disembunyikan/dipulihkan, lebar sidebar dan
  dialog Preferences di-clamp. Belum diuji di iPad sungguhan.
- [x] **M12. Privacy page: daftar semua outbound request + toggle** · P4 · S · Selesai
  `crates/tabular-core/src/privacy.rs` + Preferences > Privacy; gate di update check/download, sync, AI, tile peta,
  Handoff; log sesi (host+path saja).

---

## Keunggulan Tabular yang tidak ada di TablePro (dipertahankan)

Windows/Linux native · HTTP client + AI + code export · E2E zero-knowledge sync lintas platform
dengan teams dan CRDT collab · Diagram dengan groups, notes, repo linking, Mermaid, LOD ·
Folder HTTP API ber-repository: generate endpoint (AI), badge endpoint per tabel di diagram,
integration test AI lintas repo ·
Obsidian vault sebagai knowledge · Multi CLI agent chat (agy, claude, gemini) · Wasm plugin
exporter/ORM generator · Query data-flow diagram · Index check badge · Semantic history search ·
AST query optimizer · Two-way schema sync.

---

## Pilihan saya

Tulis urutan, batasan, atau catatan di sini, misalnya:

```
Mulai dari: A1, B1, B4, C1, F1, F2, F3
Tunda: L*, M4, M5
Catatan: ...
```
