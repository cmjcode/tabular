# ADR 0056: Audit terjadwal, tren, dan sync suite/data check/audit ke tim (Wave 6F)

Tanggal: 2026-12-19 · Status: Diterima, diterapkan di Wave 6F

## Konteks

Roadmap §3.6 butir 7 meminta audit terjadwal, tren lintas run, dan berbagi
suite integration test, Data Health checks, serta hasil audit dengan tim.
Data Health sudah punya jadwal harian (`data_checks::CheckSchedule`,
`schedule_due`) dan sync project sudah membawa business flows dengan aturan
"yang lebih baru menang" (ADR 0013). Suite dan pengaturan audit bisa memuat
hal pribadi: nilai variabel rahasia, token literal di langkah, pilihan AI,
jadwal, dan persetujuan uji aktif (ADR 0053).

## Keputusan

1. **Satu aturan jadwal.** `AuditSettings::schedule` memakai
   `CheckSchedule`; `model::audit_due` memanggil `data_checks::schedule_due`.
   Run yang terlewat saat aplikasi tertutup berjalan sekali ketika aplikasi
   dibuka di hari yang sama, tidak diulang per hari. Saat aplikasi tertutup:
   cron + `tabular audit`.
2. **Run terjadwal hanya aturan.** Tanpa AI, tanpa Active API, dan
   `allow_production_probes = false`. Run ditandai `AuditRun::scheduled`.
   Penjadwal memuat masukannya di thread latar tiap 60 detik; render hanya
   mengambil hasil. Satu audit per project: run terjadwal menunggu run
   manual, dan Run manual menunggu run terjadwal. Run milik operator lain
   (hasil sync) tidak dihitung sebagai run terakhir jadwal sendiri.
3. **Tren murni** (`security_audit/trend.rs`): temuan aturan terbuka per
   severity dari 50 run terakhir, baru/diperbaiki memakai `model::diff`; run
   tidak lengkap ditandai, tidak dibuang.
4. **Sync suite** (`sync/sync_suites.rs`): nilai variabel rahasia dikirim
   kosong; suite dengan rahasia literal di sebuah langkah (atau kolom data
   set bernama rahasia) tidak dikirim dan user diberi tahu; path file data
   set tidak dikirim. Masuk: per id yang lebih baru menang, jam remote yang
   lebih dari sehari di depan dipotong ke sekarang, nilai rahasia lokal
   dipertahankan, tidak pernah menghapus.
5. **Sync data check:** `DataCheckSet::updated_at` hanya berubah saat daftar
   check berubah, bukan saat jadwal berubah. Jadwal tidak pernah dikirim dan
   jadwal lokal dipertahankan saat pull.
6. **Sync audit** (`sync/sync_audit.rs`): hanya penerimaan risiko, jejak
   Reopen (`Tombstone`), dan run terbaru. Per fingerprint kejadian terbaru
   menang; waktu sama -> terima menang. Penerimaan kini menyimpan waktu
   lengkap RFC 3339 (tampilan tetap tanggal), karena tanggal saja tidak bisa
   mengurutkan terima dan Reopen di hari yang sama. Run remote disimpan
   sekali per `run_id`.

## Konsekuensi

- `SharedProject` mendapat `test_suites`, `data_checks`, `audit`, semuanya
  tidak ditulis bila kosong, jadi payload lama tetap sama. `SharedProject`
  tidak lagi `PartialEq` (suite tidak membandingkan diri).
- Pull menulis store suite, data check, dan audit di jalur pull yang sama
  dengan business flows; kegagalan dilaporkan lewat `persist_notice`.
- Suite dengan token literal tidak pernah sampai ke tim sampai rahasianya
  dipindah ke variabel.
