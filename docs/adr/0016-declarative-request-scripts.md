# ADR 0016: Script request deklaratif di REST client

Tanggal: 2026-12-18 · Status: Diterima, diterapkan di Wave 2B (`roadmap/wave-2b-variables-and-scripts`).

## Konteks

Roadmap §3.2 butir 8 meminta skrip pre/post-request seperti Postman dan Bruno, dengan
keputusan terbuka: engine JavaScript tersemat (QuickJS lewat `rquickjs`) atau langkah
deklaratif tanpa engine. Butir 4 meminta variabel dinamis (`{{$uuid}}`, `{{$timestamp}}`)
dan ekstraksi variabel dari respons di klien ad-hoc, dengan memakai ulang `Extract` milik
suite integration test.

Pemakaian skrip Postman yang paling umum adalah tiga hal: mengisi id atau waktu sebelum
kirim, menyimpan token dari respons login, dan memeriksa status atau satu field. Suite
integration test (ADR 0006) sudah punya model `Extract` dan `Assertion` beserta evaluatornya
(`http_tests::read_target`, `evaluate`).

Di repo belum ada engine skrip. `wasmi` menjalankan plugin, bukan skrip pengguna.

## Keputusan

1. **Script deklaratif per request** (`src/http_script.rs`, `RequestScript`) dengan tiga
   daftar:
   - `before`: baris `SetVar { var, value, enabled }`. `value` adalah template
     (`{{$uuid}}`, `order-{{id}}`) yang dievaluasi berurutan tepat sebelum kirim, sehingga
     baris kedua boleh memakai baris pertama dan nilai dinamis sama di seluruh request.
   - `extract`: `http_tests::Extract` yang sama dengan suite (`json:`, `header:`, `cookie:`,
     `status`, `body`).
   - `assertions`: `http_tests::Assertion` yang sama dengan suite; hasilnya tampil di tab
     respons "Checks". Extract yang tidak menemukan nilai dihitung sebagai check gagal dan
     tidak mengubah nilai lama.
2. **Variabel dinamis** (`src/http_vars.rs`): `$uuid`/`$guid`/`$randomUUID`, `$timestamp`,
   `$timestampMs`, `$isoTimestamp`, `$randomInt`, `$randomString`, `$randomEmail`. Nilai baru
   per kemunculan; variabel pengguna dengan nama sama tetap menang. Tanpa crate baru (UUID v4
   dari `rand`).
3. **Nilai hasil script hanya untuk sesi.** `RuntimeVars` di `Tabular` menyimpan variabel per
   collection dan per environment aktif (`scope_key`: id workspace atau `loose:<project>` untuk
   request lepas, ditambah environment project dan environment host API). Mengganti
   environment berarti memakai set lain, sehingga token Development tidak terkirim ke
   Production; kembali ke Development memulihkan nilainya. Nilai sesi menimpa environment
   project, kecuali di tab langkah suite. Nilai tidak pernah ditulis ke disk, ke file sesi, atau ke
   sync, dan tidak dikirim ke AI. Tampilan memakai `display_var_value` sehingga nama yang
   tampak rahasia tersamar.
4. **Script tersimpan bersama request.** `SavedRequest::script` ikut file collection dan
   blob body terenkripsi di sync; script kosong tidak diserialisasi, sehingga file lama tidak
   berubah dan checksum sync lama tetap sama. Script dari versi lebih baru yang gagal dibaca
   disimpan utuh di `RequestScript::unsupported` dan dikirim balik apa adanya, jadi tidak
   terhapus oleh push berikutnya.
5. **Runner suite mengabaikan script request.** Langkah suite sudah punya extract dan
   assertion sendiri; menjalankan keduanya akan mengekstrak dua kali. Tab langkah suite
   menampilkan catatan, bukan editor script.

## Opsi yang ditolak

**Engine JavaScript tersemat (`rquickjs`).**
- Menambah library C ke setiap target, termasuk `staticlib` iOS dan Windows; build silang
  dan CI menjadi lebih berat.
- Butuh sandbox yang ketat: tanpa akses file, tanpa jaringan, batas waktu dan memori.
- Kompatibilitas pola Postman berarti meniru permukaan `pm.*` (`pm.environment`,
  `pm.response.json()`, `pm.test`, `pm.expect`), yang merupakan proyek tersendiri.

## Kapan ditinjau ulang

Bila pemakai meminta logika yang tidak bisa dinyatakan dengan tiga daftar di atas (misalnya
perulangan, tanda tangan HMAC buatan sendiri, atau transformasi body), dan permintaan itu
muncul berulang. Kandidatnya tetap `rquickjs`, sebagai plan terpisah dengan ADR baru.

## Batas untuk engine JS di masa depan

Engine skrip apa pun yang ditambahkan nanti tidak boleh mendapat:
- akses sistem file;
- akses jaringan selain request yang sedang dikirim;
- rahasia dari keychain (`src/secrets.rs`) atau password koneksi; skrip hanya melihat
  variabel yang sudah tampak di request.

## Konsekuensi

- Pemakai bisa login sekali, menyimpan token dari respons, lalu memakai `{{token}}` di request
  lain dalam collection yang sama tanpa menyalin nilai.
- Variabel sesi hilang saat aplikasi ditutup. Nilai tetap disimpan di environment project.
- Popover Variables di URL bar dan perintah Tools › Show HTTP Variables / Clear HTTP Session
  Variables menampilkan dan menghapus variabel sesi.
