# ADR 0018: Import, ekspor, dan re-sync collection API

Tanggal: 2026-12-19 · Status: Diterima, diterapkan di Wave 2D (`roadmap/wave-2d-import-export`).

## Konteks

Roadmap §3.2 butir 2 meminta impor OpenAPI 3 / Swagger 2 menjadi collection, sinkron ulang
saat spec berubah, impor Insomnia dan HAR, serta ekspor Postman v2.1. Importer lama (Yaak,
Postman, Flexurio) berjalan di thread UI, mengganti collection dengan id yang sama, dan
menyimpan token apa adanya. `save_workspaces` menulis field auth `SavedRequest` sebagai JSON
biasa; enkripsi file collection di luar cakupan gelombang ini.

## Keputusan

1. **Satu modul headless** `src/http_import/`: `parse_document` (JSON, atau YAML lewat
   `repo_setup::yaml`), `detect`, `import_any` / `import_any_detected`, importer per format,
   `resync`, `export_postman`, `export_openapi`. Tanpa jaringan dan tanpa `window_egui`; URL
   diambil oleh job UI (`window_egui/http_import_ui.rs`) dengan pengaturan klien HTTP.
2. **Import tidak menulis rahasia literal.** `import_any_detected` mengosongkan token bearer,
   password, nilai API key, semua `HttpAuthExtra::SECRET_FIELD_NAMES`, header
   `Authorization`/`Cookie` dan header/param/variabel environment bernama sensitif
   (`http_tests::is_sensitive_var`) di setiap format, termasuk Postman, lalu memberi satu
   peringatan berisi jumlahnya. Rujukan `{{var}}` dibiarkan. `import_postman_json` sendiri
   tidak berubah.
3. **Import tidak pernah mengganti collection.** Nama yang sudah ada mendapat akhiran
   " (2)", " (3)"; id yang bentrok diganti. Collection baru masuk ke daftar hanya setelah
   tersimpan.
4. **Re-sync mencocokkan operasi lewat `(method, route)`.** Spec asal disimpan di
   `HttpWorkspace::openapi_source` (lokasi, SHA-256 teks, waktu). Hash sama berarti tidak ada
   perubahan. Request tanpa `route` tidak disentuh; operasi yang hilang dipindah ke folder
   "Removed from spec", tidak dihapus; perubahan pengguna (nama, auth, script, nilai baris,
   body, host) dipertahankan; ringkasan rencana dikonfirmasi sebelum ditulis.
5. **Ekspor tanpa kredensial secara bawaan.** Postman v2.1 memakai kunci yang sama dengan
   yang dibaca importer Postman, sehingga round-trip bisa dites; nilai rahasia kosong kecuali
   "Include credentials" dicentang. OpenAPI 3 tidak pernah menulis kredensial.
6. **Importer Postman membaca auth collection/folder** sebagai `ParentAuth`, request tanpa
   `auth` menjadi "Inherit from Parent" (semantik Postman), query di `url.raw` tidak
   disimpan dua kali, dan baris `formdata` bertipe file menjadi `form_files`.

## Opsi yang ditolak

- **`$ref` jarak jauh** (file lain atau URL): akses jaringan/berkas yang tidak diminta
  pengguna. Spec yang di-bundle (`redocly bundle`) adalah jalan keluarnya.
- **Crate YAML baru**: subset `repo_setup::yaml` cukup untuk spec dan Insomnia v5 yang
  umum; YAML yang tidak terbaca memberi pesan jelas, bukan collection kosong.
- **Menyimpan token hasil import ke secret store**: collection belum punya penyimpanan
  rahasia per field; menulis ke JSON biasa melanggar aturan rahasia. Pengguna mengisi ulang
  nilai di auth collection atau environment project.

## Konsekuensi

- Pengguna yang mengimpor Postman/Insomnia dengan token literal harus mengisinya lagi.
- Wave 7C memakai `http_import::openapi::import_openapi3` dan `resolve_ref` /
  `sample_from_schema` apa adanya.
- Enkripsi file collection (`save_workspaces`) tetap menjadi tindak lanjut tersendiri.
