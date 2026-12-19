# ADR 0061: Dokumentasi API dari collection, contoh respons dan business flow

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19 (Wave 7D)

## Konteks

Tabular sudah menyimpan semua bahan dokumentasi API sebuah project: collection HTTP
(folder, request, deskripsi, parameter, header, body, jenis auth, tabel terkait, lokasi
route), contoh respons (Wave 7C), business flow hasil analisis AI dan environment project.
Tim masih menulis dokumentasi API terpisah, dan hasilnya cepat basi. Dokumen yang dibagikan
ke luar tim tidak boleh memuat token, password, cookie atau variabel rahasia.

## Keputusan

1. **Satu model, beberapa renderer** (`src/api_docs/`, headless): `model::build` menyusun
   satu `ApiDoc` (data polos, `Serialize`) dari data yang diberikan pemanggil; `markdown`,
   `html`, `pdf` dan JSON membaca model yang sama. Pola yang sama dengan `ReportDoc` milik
   Security Audit.
2. **Redaksi di satu tempat** (`redact.rs`). Renderer tidak pernah membaca `SavedRequest`.
   Auth hanya jenisnya (termasuk sumber pewarisan folder/collection). Header `Authorization`,
   `Proxy-Authorization`, `Cookie`, `Set-Cookie`, nama yang lolos
   `repo_setup::env_files::is_secret_key` (`-` diganti `_`), dan nilai `Bearer …`/`Basic …`
   menjadi `<redacted>`. Body JSON: nilai di bawah kunci rahasia diganti secara rekursif;
   body lain dipindai pola `key=value`, `"key": "value"`, `<key>value</key>`. Userinfo URL
   dan parameter query rahasia disamarkan. Path file lokal tinggal nama file. Nilai yang
   hanya berupa `{{variabel}}` tetap tampil karena tidak memuat rahasia.
3. **Keychain tidak pernah dibaca**: hanya `EnvVar` dengan `secret == false` (dan nilainya
   tidak terlihat rahasia menurut `is_secret`) yang disubstitusikan ke `{{name}}`. Variabel
   rahasia dan yang tidak diketahui tetap `{{name}}` dan tercantum sebagai "secret"/"not set".
   `project::environment` tidak dipakai.
4. **Urutan collection**: folder lalu request sesuai urutan collection; path endpoint memakai
   aturan mock server (`mock_server::routes::request_template`). Anchor unik ASCII
   `[a-z0-9-]` sehingga aman di `id`/`href`. Langkah business flow ditautkan lewat
   `business_flows::resolve_step` dengan satu `FolderCatalog` berisi semua request.
5. **HTML mandiri**: satu berkas, CSS inline, tanpa JavaScript dan tanpa resource luar;
   semua teks lewat `security_audit::report::escape_html`. Markdown meng-escape `|` di sel
   tabel dan memakai fence yang lebih panjang dari deretan backtick di isi.
6. **Penulis PDF bersama**: primitif tata letak dan penulis objek/xref dipindah dari
   `security_audit/pdf.rs` ke `src/pdf_writer.rs` tanpa mengubah urutan operasi laporan
   audit (header/footer lewat `stamp_header_footer`). Data dictionary (roadmap §3.5 butir 6)
   bisa memakai penulis yang sama.
7. **Contoh besar dipotong** di 16 KB per contoh (setelah redaksi) dengan catatan ukuran
   total; PDF membatasi 60 baris per blok kode. Penyusunan dan penulisan berkas berjalan di
   job latar belakang (`spawn_then_once` + `spawn_blocking`); bahan di-snapshot dulu.
8. **CLI** `tabular docs <project> --out <file>` untuk CI; format mengikuti ekstensi.

## Akibat

- Dokumen selalu mengikuti collection; tidak ada sumber kedua yang perlu dirawat.
- Predikat nama rahasia sengaja lebar (`author` ikut tersamarkan karena memuat `AUTH`):
  lebih baik tersamar berlebih daripada bocor.
- Header contoh respons selain `Content-Type` tidak dicetak.
- Belum ada: ekspor OpenAPI dari model yang sama, JSON Schema dari contoh, publikasi
  (upload situs statis, tautan berbagi lewat server sync).
