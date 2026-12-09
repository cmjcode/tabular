# ADR 0012: Quick test dan "What to fix" di Integration Testing

Tanggal: 2026-12-09 · Status: Diterima, diterapkan 2026-12-09

## Konteks

Integration Testing (ADR 0006) lengkap, tetapi sulit dipakai pertama kali:
toolbar padat, tiga panel sekaligus, dan suite kosong harus dibangun langkah
demi langkah. Laporan menampilkan satu kartu per langkah yang gagal, sehingga
satu login yang gagal muncul sebagai belasan kartu "Not sent", dan user harus
menebak sendiri apakah yang salah server, kode API, atau tesnya.

Sempat diusulkan "Web App testing" (URL + akun, AI menguji UI web). Keputusan:
tidak dibangun sekarang. Tabular adalah client database dan API; pengujian UI
browser butuh engine browser dan pemeliharaan selector yang di luar fokusnya.
Masalah nyata user adalah kemudahan, jadi Integration Testing yang
disederhanakan.

## Keputusan

1. **Form Quick test** (`window_egui/integration_test_quick.rs`) menjadi
   tampilan awal suite kosong: server, sign in, apa yang diuji, kedalaman.
   Logika headless di `src/http_test_quick.rs` (tanpa `window_egui`): deteksi
   request login dengan skor, langkah Setup `s_login`, probe login untuk mencari
   lokasi token, filter folder/area, dan langkah "Quick check" tanpa AI.
2. **Dua kedalaman.** *Quick check*: GET tanpa parameter path, status < 400,
   tanpa AI dan tanpa data. *Full flows*: AI merancang alur, lalu validasi
   otomatis (selalu, tidak tergantung pengaturan auto-validate).
3. **Password tidak pernah ke AI.** Prompt hanya menyebut `{{login_password}}`.
   Dalam project dengan environment, password disimpan di keychain lewat
   `project_ui::save_login_vars`; selain itu di variabel suite. Gagal simpan
   ditampilkan sebagai error, bukan diam-diam disimpan di memori.
4. **Production ditolak** untuk Quick test dan cek login.
5. **"What to fix"** (`src/http_test_findings.rs`): kegagalan dikelompokkan per
   penyebab. Langkah yang terblokir digabung di bawah penyebabnya. Setiap temuan
   punya pemilik (Environment, API bug, Test, Check) dan satu tindakan. Daftar
   yang sama dipakai UI, laporan Markdown/HTML/JSON, CLI `tabular test`, dan MCP
   (`findings`).
6. **Tampilan tab**: Quick test, Results, Steps, History. Results menampilkan
   "What to fix" lalu Details. Panel group hanya tampil otomatis bila ada lebih
   dari satu group, panel detail hanya saat langkah dipilih, variabel pindah ke
   jendela sendiri. Dialog konfirmasi run hanya muncul bila perlu (Production,
   lint error, atau data tanpa cleanup).
7. **Menu folder "Generate Integration Tests (AI)…"** membuka form Quick test
   dengan folder itu dicentang. Jendela generate multi-suite yang lama dihapus;
   "Design new suites" di bar AI tab tetap ada.

## Konsekuensi

- Field baru `HttpTestSuite::quick` (`serde(default)`), file suite lama tetap
  terbaca.
- Deteksi login berbasis heuristik; bila salah, user memilih request lain atau
  "Let AI find it".
- `integration_test_ui.rs` tetap besar; kode baru ditaruh di modul terpisah.
