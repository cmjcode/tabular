# ADR 0017: Schema Compare lengkap dengan skrip maju dan rollback

Tanggal: 2026-12-18 · Status: Diterima, diterapkan 2026-12-18

## Konteks

Dialog "Schema Diff" lama hanya membandingkan nama dan tipe kolom, tidak mendukung SQL Server,
dan memanggil `block_on` dari jalur render. Mode Structure di dialog Compare hanya kolom dan
primary key. README mengklaim lebih dari itu. Pengguna butuh satu fitur yang membandingkan
seluruh skema (indeks, foreign key, check, view, routine, trigger) dan menghasilkan skrip
yang bisa dijalankan serta skrip untuk membatalkannya.

## Keputusan

1. **Modul headless `src/schema_compare/`**: model (`SchemaModel`), query katalog per jenis
   objek untuk satu skema penuh (`catalog_sql`), pembaca (`fetch`, SQLite lewat pragma per
   tabel), diff murni (`diff`), penyusun skrip murni (`script`), dan apply (`apply`).
   UI ada di `window_egui/schema_compare_{ui,jobs}.rs` sebagai tab; tab menggantikan dialog lama.
2. **Rollback bukan generator kedua.** `down = forward_script(diff_schema(target, source))`,
   dibatasi pada perubahan yang benar-benar dijalankan `up` (tanpa drop di `up` = tanpa create
   di `down`). Data yang dihancurkan `up` (kolom/tabel di-drop, tipe dipersempit) menjadi
   peringatan di kedua skrip; rollback tidak berpura-pura memulihkan data.
3. **Urutan dependensi tetap:** drop trigger, drop view, drop routine, drop FK/check, drop
   indeks, buat/ubah/drop tabel, indeks, FK, check, routine, view, trigger. Routine dibuat
   sebelum view (view boleh memanggil fungsi). View diurutkan topologis berdasarkan view lain
   yang disebut definisinya. View yang membaca tabel yang kolomnya diubah atau di-drop, atau
   view yang dibuat ulang, dibuat ulang di sekitar perubahan itu, secara transitif.
4. **Definisi dinormalisasi** sebelum dibandingkan (spasi, `;` akhir, `DEFINER=`, `SQL SECURITY`,
   `ALGORITHM=UNDEFINED`, `CREATE OR REPLACE`, huruf di luar literal), sehingga database yang
   dibandingkan dengan dirinya sendiri selalu kosong.
5. **Lintas engine:** tabel, kolom, indeks dan FK diterjemahkan; view, routine, trigger dan check
   menjadi baris `-- manual:` dengan nama objek, tidak pernah DDL dialek sumber.
6. **Drop mati secara bawaan** (`-- skipped drop:`). SQLite tidak bisa mengubah FK/check di tempat:
   `-- manual: rebuild table ...`.
7. **Apply selalu lewat `connection_safety::assess`** per statement (`apply::preflight`/`check`,
   diperiksa ulang di job). Read-only menolak sebelum statement pertama, Confirm-writes bertanya
   sekali dengan jumlah statement, skrip dengan drop butuh `type_to_confirm` nama database.
   PostgreSQL, SQLite dan SQL Server menjalankan skrip dalam satu transaksi; MySQL satu per satu
   dan melaporkan berapa yang sudah tersimpan. "Apply to Target" di dialog Compare lama ikut
   lewat pemeriksaan yang sama.

8. **Apply memakai snapshot.** Dialog konfirmasi menyimpan salinan statement dan target saat
   dibuka; itulah yang dijalankan. Apply dimatikan bila sisi, schema atau jenis objek berubah
   sejak compare terakhir, dan setelah apply berhasil sampai compare berikutnya. Setiap apply
   butuh konfirmasi.
9. **Dialog konfirmasi apply adalah modal sendiri**, bukan `style::confirm_dialog`: dialog ini
   perlu menampilkan alasan Safety per judul, peringatan data, dan `type_to_confirm` di satu
   kartu; `confirm_dialog` hanya punya satu pesan. Gayanya memakai helper modal yang sama
   (`modal_window_frame`, `render_modal_header`, `modal_card_frame`).

## Konsekuensi

- Satu entri menu (Database > Schema Compare…); kunci palette lama `Database: Schema Diff`
  tetap membuka tab baru.
- Di luar cakupan: sequence, enum/tipe buatan, partisi, grant, komentar.
- Wave 3B (migrasi) memakai `MigrationScript`.
