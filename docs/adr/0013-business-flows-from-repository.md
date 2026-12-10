# ADR 0013: Business flows dari repository untuk Quick test

Tanggal: 2026-12-10 · Status: Diterima, diterapkan 2026-12-10

## Konteks

Quick test (ADR 0012) memakai bahasa URL dan nama variabel. Pengguna yang
berpengalaman malas mengisinya; yang junior belum hafal endpoint aplikasinya dan
tidak bisa menilai apakah isiannya benar. Tabular sudah bisa membaca repository
git secara read-only dan bertanya ke AI (Generate Endpoints, flow card diagram).
Desain lengkap: `docs/superpowers/specs/2026-12-10-quick-test-from-repo-design.md`.

## Keputusan

1. **Business flows milik project**, bukan suite (`src/business_flows.rs`,
   headless): `BusinessFlowSet` berisi ringkasan, server, login, dan daftar
   `BusinessFlow` (judul, tujuan, langkah method + path). Disimpan atomik di
   `<data dir>/business_flows/<project id>.json`.
2. **Pembacaan repository** (`src/http_test_repo_plan.rs`): job latar belakang
   lewat `repo_scan`. AI menerima katalog endpoint dan membaca repo sendiri
   (Claude Code/Gemini) atau cuplikan (mode API key). Id di luar katalog dan alur
   tanpa langkah valid dibuang; tanpa alur tersisa menjadi error terbaca.
3. **Tabular mengecek sendiri sebelum konfirmasi**: server (GET base URL) dan
   login (probe, hanya bila password tersimpan), memakai variabel yang sama
   dengan runner (`initial_vars_with`). Di Production pengecekan dilewati dan
   run ditolak.
4. **Kartu usulan** menggantikan bagian form sampai diterima: setiap URL disertai
   asal dan tujuan, alur bisa dibuka. Tiga tombol: Use this and run, Use without
   running, Discard.
5. **Menerima usulan** menyimpan set ke store project, mengisi `QuickSetup`
   (login, folder, depth Full flows, `flow_ids`). Password yang diketik tidak
   pernah dikirim ke AI atau dibagikan; secret di balasan AI disamarkan. Nilai
   yang ada tidak ditimpa; satu aturan base URL seperti runner: suite (tidak
   kosong), environment, usulan AI, origin katalog.
6. **Generate langkah**: katalog dibatasi ke request alur terpilih + login; satu
   group per alur bernama judul alur; langkah lama dengan group itu diganti.
7. **Hasil per alur**: kartu "Flows" di Results (passed / failed at / not run)
   lewat `StepResult.group` == judul alur.
8. **Katalog kosong**: tombol yang sama menjalankan Generate Endpoints dulu,
   menunggu job selesai, lalu membaca repo.
9. **Id alur stabil** saat "Read again" (judul sama mewarisi id); judul kembar
   diberi akhiran " (2)".
10. **Langkah dirujuk lewat method + path**; id `SavedRequest` berbeda per komputer.
    Resolusi lokal: id sama, lalu `saved_request_key`. Yang tidak ketemu tampil
    "Not in your API requests yet".
11. **Sync menumpang payload project** (`SharedProject::business_flows`,
    `serde(default)`), kunci enkripsi yang sama.
12. **Penggabungan terpisah dari project**: `BusinessFlowSet.updated_at`; set remote
    menggantikan lokal bila lebih baru, seluruh set (tanpa merge per alur).
13. **Akses baca-saja**: set disimpan lokal dengan catatan di kartu.
14. **Isi yang dibagikan** hanya yang ada di set; tanpa password, token, hasil
    pengecekan, atau pilihan centang.
15. **Menu bar**: Project > Quick Test from Repository (AI) membuka form project
    aktif dan memulai pembacaan repo.
(Keputusan rinci K1-K19 ada di spec di atas.)

## Konsekuensi

- Store baru `business_flows/`; field baru `SharedProject::business_flows` dan
  `QuickSetup::flow_ids` (keduanya `serde(default)`, data lama tetap terbaca).
- Mutu usulan tergantung backend AI. Mode API key hanya melihat cuplikan (README,
  `.env.example`, compose, seeder, daftar route), dengan secret disamarkan
  sebelum dikirim.
- Menghapus semua alur tidak merambat ke anggota tim; set terbaru menang, tanpa
  merge per alur.
- Export All / restore tidak memuat business flows (tidak memuat project).
- Full flows dengan alur terpilih mengganti langkah lama di group bernama judul
  alur itu, tetapi baru setelah langkah baru berhasil dibuat; generate yang gagal
  atau dibatalkan tidak menghapus apa pun.
- `repo_key` lokal (`file:...`) tidak ikut dibagikan.
- Tahap 2: kanvas diagram, konteks AI chat, tool MCP `list_business_flows`,
  penggabungan per alur.
