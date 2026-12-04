# ADR 0011: Penjelasan diagnostik, lint live, dan dokumentasi di editor

Tanggal: 2026-12-03 · Status: Diterima. Fase 1 (kartu diagnostik) dan fase 2 (lint live)
diterapkan 2026-12-03; fase 3 (panel dokumentasi autocomplete) dan fase 4 (hover identifier)
direncanakan.

## Konteks

Diagnostik live (ADR 0009) sudah menandai kesalahan, tetapi tooltip-nya hanya berisi satu
baris pesan dan satu hint. Tidak ada penjelasan "kenapa", tidak ada contoh, tidak ada kode
yang bisa dicari. Kode error server (SQLSTATE, errno MySQL, nomor SQL Server) dibuang. Lint
gaya dan saran index (`query_tools::lint_sql`, `index_advisor`) hanya muncul sebagai toast
setelah eksekusi. Untuk saran index, `block_on` bahkan dijalankan di thread UI. User meminta
saran yang menjelaskan masalah secara rinci, seperti linter di VSCode.

## Keputusan

1. **Registry penjelasan statis** (`query_diagnostics/explain.rs`).
   - Setiap `DiagCode` punya id stabil berpita per keluarga: SQL1xxx sintaks, SQL2xxx skema,
     SQL3xxx server, SQL4xxx lint, MDB5xxx MongoDB, RDS6xxx Redis.
   - Setiap id juga punya judul, penjelasan 1–3 kalimat, dan contoh salah/benar.
   - Id hanya ditambah, tidak pernah dinomori ulang.
   - `DiagCode::ALL` dijaga oleh `match` exhaustive, sehingga varian baru tanpa entri tidak lolos
     kompilasi.
   - Ada tes yang memastikan `docs/QUERY_DIAGNOSTICS.md` memuat heading `### <id>` untuk setiap
     kode. Dengan begitu tautan "Learn more" selalu mendarat di anchor yang ada.
2. **Tetap satu tipe `LintMessage`** (sejalan dengan ADR 0009). Tipe ini hanya ditambah dua field:
   - `related` berisi lokasi terkait: tabel di scope, atau tempat alias dideklarasikan.
   - `server_code` berisi kode asli server yang sudah berlabel.

   Field `suggestions` tidak diubah. Label tombol perbaikan diturunkan dari kode lewat
   `DiagCode::fix_label`, sehingga 20+ produsen dan tesnya tetap sama.
3. **Kode server disimpan, bukan dibuang.**
   - `locate::split_server_code` memisahkan prefix dari teks pesan untuk MySQL dan SQL Server.
   - `validate.rs` mengisi kode dari objek error driver: SQLSTATE untuk PostgreSQL, errno ditambah
     SQLSTATE untuk MySQL, dan kode SQLite.
4. **Kartu hover memakai `egui::Area` manual, bukan tooltip egui.**
   - Tooltip egui 0.36 baru interaktif setelah satu frame. Selain itu `response.hover_pos()`
     bernilai `None` saat pointer ada di layer tooltip, jadi kartu hilang sebelum tombolnya bisa
     diklik.
   - Kartu (`diag_hover_card`, `Order::Tooltip`) dibuka setelah hover intent 300 ms. Kartu tetap
     terbuka selama pointer berada di atas span atau kartu.
   - Kartu ditutup oleh Esc, klik di luar, atau perubahan teks.
   - `Cmd+Shift+Space` (`Action::ShowHover`) menyematkan kartu untuk kursor.
   - Renderer kartu (`window_egui/editor_info_card.rs`) dibuat generik. Fase 3 dan 4 akan
     memakainya ulang.
5. **Lint gaya dan performa menjadi lapisan di `query_diagnostics`** (`lint.rs`, sumber `Lint`).
   - Lint berjalan per statement setelah pemeriksaan sintaks. Lint tidak berjalan bila ada error
     sintaks, skrip prosedural, atau placeholder template.
   - Aturannya berbasis token pada kedalaman 0, bukan `contains("WHERE")`.
   - Saran index memakai `index_advisor` yang sama, dengan `AdviceKind` untuk memilih kode.
     Saran ini hanya muncul bila index map koneksi sudah dimuat (`SchemaSnapshot::indexes` bukan
     `None`), agar tidak menebak.
   - `query_tools::lint_sql` menjadi pembungkus `lint::check_text`, sehingga toast eksekusi,
     agent, dan squiggle memakai aturan yang sama.
   - Saat lint live aktif, toast lint setelah eksekusi dan `block_on` saran index di jalur
     eksekusi tidak dijalankan.
6. **Filter preferensi di `diagnostics_jobs::merge`**, setelah `qd::merge`.
   - `live_lints` mematikan semua item `Lint`.
   - `disabled_diag_codes` berisi id yang dipisah koma, ditambahkan lewat "Hide this rule".
     Daftar ini menyembunyikan aturan per id.
   - Keduanya disimpan di `AppPreferences` dan bisa dipulihkan di Preferences > Editor > Error
     checking.
7. **Fase berikut (rencana).**
   - Fase 3: modul dokumentasi keyword/fungsi statis per dialek (`autocomplete/docs.rs`).
     `column_cache` mendapat kolom `is_nullable`, `column_default`, dan `comment` lewat
     `ALTER TABLE ADD COLUMN` idempoten. Panel dokumentasi tampil di samping popup autocomplete.
   - Fase 4: resolver hover headless (`autocomplete/hover.rs`) untuk tabel, kolom, alias, fungsi,
     dan keyword. Kartu identifier tidak pernah tampil bersamaan dengan kartu diagnostik; kartu
     diagnostik menang.

## Konsekuensi

- Teks penjelasan ada di dua tempat, yaitu registry dan docs. Tes anchor hanya menjamin heading
  ada, bukan isinya sama. Bagian "Problem codes" dibangkitkan dari registry, jadi bila teks
  registry berubah, bagian itu dibangkitkan ulang.
- `StringAsIdentifier` (SQL2010) didokumentasikan tetapi belum dipancarkan oleh pemeriksa mana
  pun.
- Saran index muncul sedikit terlambat pada koneksi baru, karena menunggu index map dari
  background. Fingerprint skema ikut menyertakan status index map, sehingga analisis diulang
  sekali saat data tiba.
- Lint `Generic` lewat `lint_sql` (agent, mode live off) tidak punya skema. Akibatnya `SELECT *`
  tidak menawarkan daftar kolom dan saran index tidak muncul. Saran index di jalur itu tetap
  memakai `index_advice_for_execution` yang lama.
