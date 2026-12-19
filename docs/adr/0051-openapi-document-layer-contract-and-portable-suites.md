# ADR 0051: Lapisan dokumen OpenAPI, contract test, dan suite portabel (Wave 6B)

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19

## Konteks

Wave 6B menambah contract test (respons langkah suite dicek terhadap dokumen
OpenAPI) dan file suite portabel untuk CI (`tabular test export`,
`tabular test run --file`). Wave 2D lebih dulu membawa importer collection
(`src/http_import/`) yang juga membaca OpenAPI/Swagger. Dua salinan pembaca
dokumen sudah mulai berbeda perilaku (tipe YAML, dialek, `$ref`, URL server),
sehingga satu lapisan dokumen dibutuhkan.

## Keputusan

1. **Satu lapisan dokumen di `src/openapi_spec.rs`.** `load_document` (JSON
   atau YAML subset, BOM, cek kunci tingkat atas yang dikenali dengan pesan
   "Could not read this YAML file…"), `resolve_ref` (hanya `#/…`, maksimal 32
   lompatan, siklus → `None`), `dialect` (`swagger: 2`/`2.0` → Swagger 2;
   `openapi: 3.0*` → 3.0; `3` atau `3.*` lain → 3.1 dengan JSON Schema
   2020-12) dan `server_urls` (variabel server diganti `default`, Swagger 2 =
   `scheme://host` + `basePath`). `http_import::parse_document`/`detect` dan
   importer OpenAPI memakainya; pembuatan contoh body dan request tetap milik
   importer, pemeriksaan respons dan cakupan tetap milik
   `http_test_contract`.
2. **YAML bertipe secara terbatas.** Parser YAML internal tidak menyimpan
   tipe skalar maupun kutip. Lapisan dokumen memulihkan tipe hanya untuk kata
   kunci skema: angka (`minimum`, `maxLength`, `multipleOf`, …), boolean
   (`nullable`, `readOnly`, `writeOnly`, `additionalProperties`, …), dan nilai
   `enum`/`const`/`default` yang berupa literal JSON, kecuali skema induknya
   `type: string` (di sana `"1"`, `'true'`, `"200"` tetap string). Skalar lain
   tetap string; importer menerima angka maupun string. Parser YAML penuh
   masih keputusan terbuka.
3. **Pencocokan path.** Base path dari server dilepas, host diabaikan, garis
   miring akhir diabaikan, segmen literal mengalahkan template, skor sama →
   urutan deklarasi (`serde_json` memakai `preserve_order`). Bila dokumen
   tidak punya base path, prefix gateway yang tidak dikenal boleh dilewati
   (cocok dari belakang) hanya untuk template yang punya minimal satu segmen
   literal; `/` dan `/{tenant}` tidak pernah menangkap semua request. Prefix
   yang dilewati disebut di hasil `contract:status`.
4. **Kepercayaan run portabel.** File suite portabel tidak membaca data dir
   Tabular (collection, pengaturan klien HTTP, koneksi). Langkah database
   ditolak kecuali `--with-saved-connections`; dengan opsi itu file suite
   memilih koneksi dan `SELECT`-nya, dan langkah berjalan sebagai klien agent
   `tabular-cli` sehingga Agent Access (Blocked, allowlist, level akses) dan
   Safety mode berlaku seperti `tabular query`. Variabel: baris perintah
   (`--var`) > file env > nilai di file suite. File env dibaca parser ketat
   tanpa ekspansi `$`; galat menyebut nomor baris, tidak pernah isinya.

## Akibat

- Perubahan cara membaca OpenAPI cukup di satu tempat; tes fixture bersama
  (`openapi_spec::tests::shared_fixture_imports_and_matches_as_contract`)
  menjaga importer dan contract test tetap sepakat.
- Dokumen YAML dengan tag, kunci kompleks, atau skalar polos multi-baris
  perlu diubah ke JSON dulu.
- Run portabel tidak punya pengaman Production (file tidak punya jenis
  environment); dokumentasi meminta mengarahkannya ke server non-Production.
