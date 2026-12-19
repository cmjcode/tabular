# ADR 0015: Security Audit database dan REST API dengan bantuan AI

Tanggal: 2026-12-10 · Status: Diterima, diterapkan 2026-12-11

Keputusan 1 diperluas oleh ADR 0053 untuk scope Active API.

## Konteks

Pengguna ingin memeriksa keamanan dan tata kelola (governance) project: koneksi database,
REST API yang tersimpan di koleksi HTTP, dan kode sumber di repository lokal, lalu menyerahkan
hasilnya sebagai laporan profesional (PDF dan Markdown). Ide awal meniru AccessFlow (gerbang
akses dan approval query, "Access Guard") dikesampingkan: yang dibutuhkan adalah audit, bukan
gerbang. Audit harus memakai AI untuk membantu pengecekan, tetapi hasilnya harus bisa dipercaya
dan diulang, tidak boleh mengubah apa pun di sistem yang diaudit, dan tidak boleh membocorkan
rahasia ke AI atau ke laporan.

## Keputusan

1. **Selalu read-only.** Database hanya dibaca lewat view katalog dengan statement baca
   (`refuse_unless_read`, tanpa riwayat query); API hanya menerima request `GET`/`HEAD` tersimpan;
   kode hanya dibaca.
2. **Aturan dulu, AI kedua.** Cek deterministik (19 database, 13 API, 11 kode) menghasilkan temuan;
   AI meninjau temuan itu dan mengusulkan temuan tambahan.
3. **AI tidak bisa mengubah verdict.** Verdict dihitung dari temuan aturan yang terbuka saja.
   Usulan AI berada di bagian terpisah ("verify before acting"); severity usulan AI hanya catatan.
4. **Tidak ada rahasia, nilai baris, atau body response yang sampai ke AI**, ke run yang
   disimpan, atau ke laporan. Header kredensial dan cookie diredaksi, body hanya diambil nama key
   JSON-nya, literal rahasia di kode diganti `«redacted»`.
5. **Probe API Production butuh persetujuan eksplisit** (dialog di aplikasi, `--allow-production`
   di CLI, `allow_production` di MCP). Tanpa persetujuan hanya cek statis yang berjalan.
6. **Batas cakupan:** maks 5.000 kolom per koneksi, 200 probe per run, 5 repository, 20.000 file,
   1 MB per file, 50 temuan per cek kode; yang terpotong dicatat di "Not checked".
7. **CLI dan MCP hanya menjalankan aturan.** Tinjauan AI hanya dari jendela aplikasi, karena
   backend AI dan persetujuan privasi ada di sana.
8. **Temuan bisa diterima dengan alasan tertulis** (minimal 10 karakter), dicocokkan dengan
   fingerprint cek + target sehingga bertahan antar-run.
9. **Setiap cek menyebut referensi** OWASP (Top 10, API Top 10, ASVS) atau CWE, atau kontrol
   umum yang jelas.
10. **Rencana Access Guard ditunda**; audit tidak memasang gerbang pada eksekusi query.
11. **Kode sumber menjadi scope ketiga** dengan 11 pola cek (rahasia, injeksi, kripto, konfigurasi,
    autentikasi, governance); nilai rahasia diredaksi sebelum disimpan.
12. **AI membaca kode pada giliran kedua** dari salinan privat commit terakhir
    (`repo_scan::isolated_copy`), tidak pernah di folder kerja user. Claude Code hanya mendapat
    Read/Grep/Glob/LS tanpa MCP; backend API hanya mendapat potongan file yang sudah diredaksi.
    Giliran ini tidak menerima fakta database/API. Usulan harus menyebut file dan baris yang
    ada, maksimal 20, dan teksnya dibersihkan.
13. **Satu `ReportDoc`** dirender ke PDF (penulis PDF sendiri, font standar, WinAnsi), Markdown,
    HTML dan JSON, sehingga isi setiap format sama.

## Konsekuensi

- Laporan bisa diulang: aturan yang sama pada fakta yang sama memberi verdict yang sama,
  dengan atau tanpa AI.
- PDF tidak butuh crate baru, tetapi hanya mendukung Latin-1; karakter lain tampil `?` (format
  lain tetap utuh).
- Data sensitif dikenali dari nama kolom/field, bukan nilai; nama yang tidak lazim bisa lolos dari
  aturan dan hanya tertangkap oleh usulan AI.
- Audit di CI tidak punya tinjauan AI; hasilnya tetap sah karena verdict berasal dari aturan.
- Lanjutan yang belum dikerjakan: uji akses dua user, probe rate-limit dan injeksi, audit
  terjadwal, sampling nilai untuk data sensitif, AI dari CLI, pemindaian kerentanan dependensi,
  rahasia di riwayat git, dan repository yang hanya dikenal lewat URL.

## Pembaruan 2026-12 (Wave 6D)

Jumlah cek sekarang 19 database, 19 REST API, 20 kode. Tambahan: kerentanan dependensi dari
lockfile lewat OSV (CODE-DEP-001), rahasia di riwayat git (CODE-SEC-003, `git log -p` dibaca per
baris dengan batas 5.000 commit / 256 MB), string entropi tinggi (CODE-SEC-004) dan bentuk token
baru, aturan Dockerfile/compose (CODE-IAC-001..006), header HTML (API-HDR-004..006), TLS lama dan
sertifikat (API-TLS-001..003), serta laporan SARIF 2.1.0. Pencarian OSV online bersifat opt-in
(setup atau `--osv`), hanya mengirim nama, versi dan ekosistem paket, lewat kategori privasi
"Dependency vulnerability lookup", dengan cache 7 hari; `--osv-db` memakai basis data lokal tanpa
jaringan. OSV yang tidak terjangkau membuat run tidak lengkap. Audit tetap read-only: tidak ada
tulisan ke database, repository atau API; koneksi TLS hanya ClientHello dan satu `HEAD`, dihitung
dalam batas probe dan tunduk pada persetujuan Production.

Detail: [docs/SECURITY_AUDIT.md](../SECURITY_AUDIT.md).
