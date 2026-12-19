# ADR 0053: Uji API aktif, opt-in per environment dan tidak pernah di Production

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19

## Konteks

ADR 0015 memutuskan Security Audit selalu read-only: database hanya dibaca katalognya, API hanya
menerima request `GET`/`HEAD` tersimpan, kode hanya dibaca. Roadmap §3.6 butir 6 meminta uji API
aktif: BOLA dengan dua akun, mass assignment, rate limit dan probe injeksi. Pemeriksaan pasif
tidak bisa membuktikan semua itu: dari header dan nama key JSON saja tidak terlihat apakah user
lain bisa membaca objek milik user pertama, apakah field istimewa diterima saat menulis, apakah
login dibatasi, atau apakah input mengubah perilaku server. Uji seperti itu mengirim request
yang dirancang, sebagian menulis data, jadi mengubah sifat audit dan butuh keputusan sendiri.

## Keputusan

1. **Scope keempat "Active API"**, terpisah dari "REST API", tidak pernah aktif bawaan. Run tanpa
   scope ini tetap persis read-only seperti ADR 0015.
2. **Opt-in per environment.** Persetujuan disimpan per (project, nama environment) di
   pengaturan audit project, dengan operator, waktu dan jenis environment saat itu. Persetujuan
   hanya bisa diberikan di aplikasi dengan mengetik nama environment. Persetujuan gugur bila
   jenis environment berubah, environment dihapus atau diganti nama, atau setelah 90 hari.
3. **Tidak pernah di Production**, maupun di environment tanpa jenis yang bisa dikenali (nama
   tanpa petunjuk dan jenis kosong). Tidak ada flag override: `--allow-production`, dialog
   Production di aplikasi dan `allow_production` MCP tidak berlaku untuk scope ini.
4. **Hanya aplikasi dan CLI.** CLI butuh `--active` dan persetujuan tersimpan; tanpa itu keluar
   dengan kode bukan nol sebelum mengirim apa pun. MCP selalu menolak scope Active.
5. **Empat probe dengan batas masing-masing:**
   - BOLA: hanya request `GET` tersimpan dengan variabel di path, dijawab 2xx untuk akun A, lalu
     dikirim ulang dengan sesi akun B; maks 50 request.
   - Mass assignment: hanya lewat langkah integration test pilihan user (`POST`/`PUT`/`PATCH`
     dengan body objek JSON), dijalankan dengan runner suite sehingga Setup dan Cleanup suite
     berlaku; data yang tertinggal dilaporkan.
   - Rate limit: 30 request dalam ≤ 3 detik ke login dengan akun yang tidak ada
     (`…@invalid.example`, tidak ada akun yang terkunci) dan ke satu endpoint `GET`.
   - Injeksi: hanya payload deteksi (kutip, template, markup) pada parameter query request `GET`,
     satu parameter sekali, dengan baseline; maks 100 request probe.
6. **Anggaran:** maks 300 request aktif per run, maks 10 request per detik (kecuali burst rate
   limit), berhenti setelah 5 error/5xx beruntun.
7. **Bukti tanpa nilai:** status, nama header, nama key JSON, jumlah, dan label payload yang
   dikirim Tabular sendiri. Body respons dan data akun lain tidak pernah disimpan, dicatat,
   dikirim ke AI atau ditulis ke laporan.
8. **Kredensial akun B** (`login_user_b`, `login_password_b`) disimpan di environment project,
   password di keychain; tidak pernah di file atau prompt.
9. **Verdict tetap dari aturan.** Laporan menyebut bahwa run memakai scope Active.

## Konsekuensi

- Audit tidak lagi selalu read-only: run dengan scope Active bisa menulis lewat langkah suite.
  Residu mungkin terjadi; dilaporkan sebagai "Not checked" dan membuat run tidak lengkap.
- BOLA bisa false negative bila id di environment bukan milik akun A atau bila akun B punya akses
  sah ke objek itu.
- Payload injeksi bisa memicu alarm WAF/IDS tim; dokumentasi meminta tim diberi tahu dulu.
- Tidak ada fuzzing, tidak ada payload yang mengubah data, dan tidak ada uji hak akses vertikal
  (butuh peta peran per endpoint).
- Keputusan 1 ADR 0015 diperluas oleh ADR ini hanya untuk scope Active API.

Detail: [docs/SECURITY_AUDIT.md](../SECURITY_AUDIT.md) bagian "Active API tests".
