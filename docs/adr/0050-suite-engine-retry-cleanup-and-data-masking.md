# ADR 0050: Retry di cleanup dan penyamaran nilai data set (Wave 6A)

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19

## Konteks

Wave 6A menambah data set (satu run suite per baris CSV/JSON), `skip_if`,
retry per langkah, JSONPath, dan assertion `matches schema`. Dua keputusan
perlu dicatat karena Wave 6B (contract test, file suite portabel, run paralel)
dibangun di atasnya.

## Keputusan

1. **Retry juga berlaku di fase Cleanup.** Langkah cleanup dengan `retry`
   memakai `http_test_control::run_with_retry` seperti langkah lain. Bendera
   `abort` dipakai sebagai sinyal batal untuk jeda retry di cleanup; `cancel`
   (Stop) tidak, karena Stop tetap menjalankan cleanup sampai selesai. Abort
   menghentikan jeda retry dalam ≤ 50 ms dan sisa data dilaporkan sebagai
   residue seperti biasa.
2. **Semua nilai kolom data set disamarkan di hasil.** Setelah tiap iterasi,
   `http_test_data::run_iterations` mengganti nilai setiap kolom (≥ 3 karakter)
   dengan `{{kolom}}` di URL, body, header, assertion, extract, sampel DB,
   residue, dan event live. Bentuk JSON-escaped dan URL-encoded (beberapa gaya
   percent-encoding dan form encoding) ikut diganti. Penyamaran terjadi sekali
   di sumber, sehingga file run, laporan (HTML/MD/JUnit/PDF), `get_test_run`
   dan `run_test_suite` MCP, CLI, dan prompt perbaikan AI semuanya bersih tanpa
   kode khusus di tiap konsumen. Prompt AI hanya memuat nama kolom.
3. **Hasil per langkah dari beberapa iterasi = yang terburuk.** Peta hasil di
   UI, matriks traceability, dan hitungan flakiness memakai
   `http_tests::worst_by_step`; temuan "What to fix" dikunci per
   (iterasi, langkah) dengan nomor baris di judulnya.

## Konsekuensi

- Nilai pendek (< 3 karakter) tidak disamarkan agar teks lain tidak rusak.
  Nilai 3 karakter yang umum (mis. `200`, `yes`) bisa mengganti potongan teks
  lain di hasil menjadi `{{kolom}}`: keterbacaan dikorbankan demi privasi.
- Wave 6B yang menambah konsumen hasil baru tidak perlu menyamarkan lagi,
  asalkan membaca `StepResult`/`Residue` hasil `run_iterations`. Jalur run
  baru yang memanggil `run_suite_with` langsung dengan variabel dari data
  wajib memakai `run_iterations` atau penyamaran yang sama.
- Retry pada langkah tulis (POST/PUT/PATCH/DELETE) setelah jawaban server
  tetap hanya peringatan lint, bukan larangan.
