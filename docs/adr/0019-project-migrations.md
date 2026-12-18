# ADR 0019: Migrasi project bernomor dengan tabel riwayat di database tujuan

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19

## Konteks

Schema Compare (ADR 0017) menghasilkan skrip maju dan rollback, tetapi skrip itu hilang
setelah dijalankan: tidak ada catatan perubahan mana yang sudah diterapkan di database mana.
Tim butuh perubahan skema yang disimpan sebagai file di project, diterapkan berurutan per
koneksi (Development, Staging, Production), dan bisa dicek dari CI.

## Keputusan

1. **Folder per project**: `<folder query>/<folder query project>/Migrations`, pola yang sama
   dengan `history_harness::file::harness_root`. Tanpa project: `<folder query>/Migrations`.
2. **Penamaan golang-migrate/dbmate**: `000001_nama.up.sql` dan `000001_nama.down.sql`. File
   tunggal `000001_nama.sql` dianggap hanya up (tanpa rollback). File lain diabaikan. Dua file
   dengan versi sama (mis. dari dua branch) adalah error yang menyebut kedua file, dan tidak
   ada yang dijalankan. File down tanpa up juga error.
3. **Riwayat di database tujuan**, tabel `tabular_schema_migrations` (`version`, `name`,
   `checksum` sha256 file up, `applied_at`, `dirty`). Riwayat ikut database-nya: restore,
   clone, atau rekan tim lain melihat status yang sama. Status hanya membaca; tabel dibuat oleh
   Apply pertama, tidak pernah oleh Status (koneksi Read-only tetap bisa melihat status).
4. **Checksum**: file up yang diubah setelah diterapkan memblokir Apply ("Changed after apply")
   sampai pengguna memilih "Accept new checksum" secara eksplisit. Perubahan itu tidak
   dijalankan ke database.
5. **Flag `dirty` untuk engine tanpa DDL transaksional (MySQL)**: baris riwayat ditulis dengan
   `dirty = true` sebelum statement pertama dan dibersihkan setelah statement terakhir.
   Kegagalan di tengah meninggalkan baris dirty, status menampilkan "Failed (partially
   applied)", dan run berikutnya menolak sampai pengguna menandainya selesai (diterapkan atau
   tidak). PostgreSQL, SQLite dan SQL Server menjalankan file plus baris riwayat dalam satu
   transaksi per migrasi. Pembatalan hanya di antara migrasi.
6. **Keamanan**: setiap statement, termasuk DDL/DML tabel riwayat, dinilai
   `schema_compare::apply::preflight` (`connection_safety::assess`) saat rencana dibuat, lalu
   dinilai ulang di `run::execute` dari file dan database saat itu. Read-only menolak, setiap
   run butuh konfirmasi, Production butuh `type_to_confirm` nama database. `DELIMITER` hanya
   didukung di file MySQL dan SQLite (routine MySQL dari Schema Compare memakai
   `DELIMITER ;;`); trigger SQLite `BEGIN …; END` digabung kembali tanpa DELIMITER. File tidak
   boleh berisi `BEGIN`/`COMMIT`/`ROLLBACK` di level teratas; header
   `-- tabular:no-transaction` memindahkan migrasi ke jalur flag `dirty` (mis. `CREATE INDEX
   CONCURRENTLY`). Statement satu file berjalan di satu sesi. Rencana yang dikonfirmasi terikat
   ke (versi, checksum) file. BOM dan CRLF dinormalkan sebelum checksum dan pemecahan.
7. **CLI `tabular migrate status|up|down`** memakai koneksi tersimpan sebagai klien
   `tabular-cli`. Menulis butuh level akses Agent (DDL tanpa persetujuan), setiap `up`/`down`
   butuh `--yes` (juga Production), mode Safety yang gagal dibaca menolak, dan `up`/`down`
   dicatat di Activity Log. `status --check` gagal bila ada migrasi tertunda.

## Alternatif yang ditolak

- **Penamaan Flyway (`V1__nama.sql`)**: tidak punya pasangan down standar. Importer folder
  Flyway/Liquibase/Prisma adalah tindak lanjut, bukan format kedua.
- **Riwayat hanya lokal (`connections.db`)**: tidak ikut database, sehingga rekan tim dan CI
  tidak melihat status yang sama.

## Konsekuensi

- Tab Migrations (Project > Migrations), tombol "Save as Migration…" di Schema Compare, kartu
  Migrations di Project Home (hanya koneksi yang sudah tersambung).
- Kode headless: `src/migrations/`, `src/migrate_cli.rs`; UI: `src/window_egui/migrations_ui.rs`.
