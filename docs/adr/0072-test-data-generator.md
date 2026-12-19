# ADR 0072: Generator data uji (Wave 7G)

Tanggal: 2026-12-19 · Status: Diterima

## Konteks

Roadmap §4 baris 7: isi tabel dengan data palsu yang sadar FK dan tipe, untuk
melengkapi integration test dan Blueprint. Data uji hanya untuk database lokal
dan test; menulis ke Production harus mustahil dari fitur ini.

## Keputusan

1. **Headless `src/test_data/`** (`meta`, `plan`, `values`, `sample`, `sql`,
   `run`, `words`); UI berupa jendela `window_egui/test_data_ui.rs` di
   `Tabular::test_data`, bukan tab khusus (tidak ada yang perlu dipulihkan).
2. **Metadata live, bukan cache.** Kolom (nullable, PK, unik satu kolom,
   identity/auto, default, generated, enum, panjang) dan FK per constraint
   dibaca dengan `SELECT` per engine; `column_cache` hanya menyimpan nama dan
   tipe. Setiap query metadata/sampling diperiksa `assess` dalam mode
   Read-only (`meta::check_read`). SQLite memakai fungsi `pragma_*`.
   PostgreSQL 12+.
3. **Urutan**: target diurutkan induk dulu. FK nullable ke diri sendiri dan FK
   nullable di dalam siklus diisi NULL lalu `UPDATE` per baris (pass kedua);
   siklus yang semua FK-nya NOT NULL ditolak (`PlanError::Cycle`) sebelum apa
   pun berjalan. FK ke tabel yang tidak diisi memakai sampel kunci yang ada
   (≤ 1000).
4. **Kunci tidak bertabrakan**: integer PK/unik mulai dari MAX + 1 dan ditulis
   eksplisit (`OVERRIDING SYSTEM VALUE` + `setval` di PostgreSQL,
   `SET IDENTITY_INSERT` di MsSQL); teks unik diberi sufiks run; PK tabel
   penghubung dijaga unik dengan pemilihan ulang.
5. **Deterministik (D3)**: `StdRng` per tabel dari seed XOR FNV-1a(nama tabel).
   Tanpa crate `fake` (D1); daftar kata sendiri, domain RFC 2606, telepon 555.
6. **Literal, bukan parameter**: nilai dirender lewat `sql_literal` agar
   pratinjau sama persis dengan yang dijalankan dan jalur transaksi yang ada
   (teks SQL) bisa dipakai.
7. **Eksekusi**: `Endpoint::execute_atomic_checked` (baru; `execute_atomic`
   mendelegasikan ke sini) menerima iterator `Result`; `Err` (Cancel) membatalkan
   transaksi di keempat engine. `run::execute` mengulang penolakan Production
   (`connection_env::effective`) dan Read-only serta `assess` per statement;
   konfirmasi lewat `style::confirm_dialog`. Batas 100 000 baris per tabel,
   500 baris per `INSERT` (MsSQL ≤ 1000). Tidak ada tool MCP (v1).

## Akibat

- Satu `UPDATE` per baris untuk FK yang ditunda: lambat untuk ratusan ribu
  baris, tetapi tetap dalam satu transaksi.
- Unik komposit selain PK tabel penghubung tidak dijaga; tabrakan membuat run
  gagal dan dibatalkan seluruhnya.
- Menjalankan ulang seed yang sama bisa bertabrakan dengan nilai unik run
  sebelumnya; UI memilih seed baru setelah run berhasil.
- Ditunda: generate dari tabel Blueprint yang belum dibuat, data set per suite
  integration test, generator dari komentar kolom via AI.
