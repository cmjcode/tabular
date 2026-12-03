# ADR 0010: Harness History, query sering dijalankan menjadi file terdokumentasi

Tanggal: 2026-12-03 · Status: Diterima, diterapkan 2026-12-03

## Konteks

User menjalankan query yang sama berulang kali, tetapi pengetahuan itu hanya ada di
`query_history`: 150 teks unik tanpa jumlah run dan tanpa penjelasan. Tim tidak bisa memakai
ulang query itu, dan AI Assistant hanya melihat potongan mirip lewat vector index. Tabular sudah
punya semua bahan yang dibutuhkan:
- `query_stats` (setiap run, 30 hari, dengan fingerprint);
- analyzer `query_diagram` untuk tabel sumber dan target;
- backend AI aktif (`ai_assistant::request_text`);
- konteks tabel `agent::context` (FK, kode, git);
- folder query per project.

## Keputusan

1. **Modul headless `history_harness`** (`mod.rs` analisis, `file.rs` format/merge,
   `prompt.rs` prompt dan validasi). Modul ini tidak bergantung pada `window_egui` dan dipakai
   oleh UI dan MCP. Namanya sengaja bukan `agent::harness`, karena modul itu adalah backend CLI
   agent.
2. **Frekuensi dari `query_stats`, teks dari keduanya.** Baris `query_history` yang tidak ada di
   stats dihitung satu run. Query agent (`connection_name` berakhiran ` (agent)`) tidak ikut.
3. **Satu file per kluster tabel, bukan per tabel.**
   - Tabel utama sebuah query adalah target tulis, atau tabel FROM pertama.
   - JOIN menyatukan kluster selama ukurannya tidak melebihi `MAX_TABLES_PER_FILE` (6). Batas ini
     mencegah satu file raksasa pada skema yang saling terhubung.
   - Nama file diambil dari tabel yang paling sering menjadi tabel utama.
4. **AI tidak pernah mengirim balik SQL untuk kurasi.**
   - Prompt memberi id `q1..qn`, dan balasan JSON hanya berisi label, tujuan, use case, dan
     catatan per id. SQL di file selalu teks asli user.
   - Literal string disamarkan `'?'`, dan kata sandi dibuang (`redact_sql_secrets`) sebelum
     dikirim.
5. **Rekomendasi divalidasi.**
   - SQL dari AI harus bisa diurai, dan semua tabelnya harus ada di `table_cache` bila cache
     terisi.
   - Fingerprint yang sudah ada di file Harness History ditolak sebagai duplikat.
   - Statement tulis tetap boleh, dengan baris peringatan, dan tidak pernah dijalankan otomatis.
6. **Merge, bukan overwrite.**
   - Case dikenali dari fingerprint `query_stats::fingerprint`.
   - SQL dan dokumentasi lama tidak ditimpa. Dokumentasi AI hanya mengisi case yang belum punya,
     dan jumlah run diperbarui.
   - File ditulis lewat file sementara lalu `rename`.
7. **Lokasi** `<query dir>/<project.query_folder>/Harness History/<koneksi>/[<db>/]<tabel>.sql`.
   File dipakai ulang di dalam project aktif, bukan folder baru per run.
8. **Kerja berat di thread latar**: analisis, panggilan AI (satu per kelompok, bisa dibatalkan,
   tercermin di Background Processes sebagai `TaskOwner::HistoryHarness`), dan perakitan konteks
   git/project.
9. **MCP `list_frequent_queries`** (read-only) memberi agent luar analisis yang sama. Penulisan
   file tetap lewat UI.

## Konsekuensi

- Query yang hanya pernah dijalankan sekali tidak muncul pada ambang bawaan (2 run). User bisa
  menurunkannya ke 1.
- CTE, subquery di FROM, dan statement yang tidak bisa diurai `sqlparser` jatuh ke
  `single_table_of_select` atau dilewati. Jumlahnya ditampilkan agar tidak hilang diam-diam.
- Rekomendasi Git butuh repository yang di-link ke group diagram. Tanpa itu job berhenti dengan
  pesan yang menjelaskan caranya.
