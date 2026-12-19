# ADR 0052: Load test untuk langkah suite (Wave 6C)

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19

## Konteks

Suite integration test hanya punya burst concurrent (maksimal 50 request
serentak, untuk race dan double submit). Roadmap §3.6 butir 3 meminta load
test: profil durasi, ramp-up dan RPS, persentil p50/p95/p99, serta grafik
throughput dan error. Load test mengirim ribuan request, jadi salah sasaran
(Production) atau salah method (request yang membuat data) jauh lebih mahal
daripada satu langkah biasa.

## Keputusan

1. **Profil load per langkah** (`HttpTestStep::load: Option<LoadProfile>`):
   `duration_s` 1..600, `ramp_up_s` 0..durasi, `vus` 1..200, `target_rps`
   opsional 1..2.000. Nilai selalu dijepit (`LoadProfile::clamped`) di runner,
   parser AI, dan editor.
2. **Hanya request baca.** Profil load pada method yang mengubah data
   (`HttpTestStep::mutates`) atau langkah DB adalah error lint dan ditolak
   runner. Cleanup per request untuk ribuan record belum dirancang.
3. **Tidak pernah ke Production.** Satu fungsi headless memutuskan:
   `http_test_load::load_allowed(suite, production)`. GUI memanggilnya di
   `start_run` saat "Run load test", CLI memanggilnya untuk `--load` (juga
   dengan `--allow-production`), MCP `run_test_suite` menolak environment
   Production bila suite punya langkah load.
4. **Tidak pernah tanpa sengaja.** Run biasa melewati langkah load (Skipped,
   "Load step: use Run load test"). Hanya `RunScope::include_load` yang
   menjalankannya; nilai itu disetel oleh tombol "Run load test" (dengan
   konfirmasi perkiraan jumlah request dan origin) dan `tabular test run
   --load`. MCP tidak pernah menyetelnya; fase cleanup juga tidak.
5. **Mesin di thread run** (`http_test_load::run_load`): `vus` worker dalam
   `std::thread::scope`, ramp-up linear, pacing global lewat satu slot
   `AtomicU64` yang tidak pernah lebih awal dari sekarang (server lambat tidak
   memicu ledakan susulan; terkirim ≤ RPS × durasi). Worker memeriksa cancel
   dan batas waktu sebelum setiap kirim; request yang sedang berjalan selesai
   dalam batas timeout klien HTTP. Tanpa pengirim paralel (tes unit) profil
   berjalan berurutan dengan satu VU (`run_load_serial`).
6. **Data yang disimpan**: per request hanya (detik kirim, latensi, status,
   gagal). Body respons dan header tidak disimpan. Gagal = tanpa respons atau
   status ≥ 400. Persentil nearest-rank (`http_test_report::percentile`, kini
   generik). Ringkasan `LoadSummary` masuk `StepResult::load`; UI menerima
   satu `TestEvent::LoadTick` per detik untuk grafik live.
7. **Assertion `load:*`** (`requests`, `rps`, `error_rate`, `p50_ms`, `p95_ms`,
   `p99_ms`, `max_ms`) dievaluasi dengan `evaluate_actual` yang sudah ada;
   target lain pada langkah load adalah error lint.

## Akibat

- Laporan Markdown/HTML punya bagian "Load" (maksimal 120 detik per langkah;
  JSON memuat semuanya), JUnit menambah `<system-out>` ringkasan load.
- Grafik live menghitung request pada detik kirim memakai sampel yang sudah
  tiba; detik terakhir bisa sedikit kurang untuk request lambat. Ringkasan
  akhir dihitung ulang dari semua sampel.
- Stop pada server yang menggantung bisa menunggu sampai timeout klien,
  karena kirim blocking tidak bisa diputus.

## Belum

- Profil load pada request tulis dengan cleanup per request.
- Skenario multi-langkah per virtual user dan load terdistribusi.
