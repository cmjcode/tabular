# ADR 0070: Log viewer (Wave 7F)

Tanggal: 2026-12-19 · Status: Diterima

## Konteks

Roadmap §4 baris 5 meminta log viewer: tail file dan log container, filter
level, lompat dari stack trace ke file. Log produksi bisa berukuran gigabyte,
dirotasi oleh logrotate, atau dipotong (`> app.log`).

## Keputusan

1. **Headless di `src/log_view/`** (`parse`, `buffer`, `source`, `links`),
   UI di `window_egui/log_viewer_ui.rs` sebagai tab khusus
   (`QueryTab::log_viewer_state`).
2. **Polling, bukan `notify`.** Thread pembaca memeriksa
   `metadata(path)` tiap 500 ms. Rotasi = identitas file berubah
   ((dev, inode) di Unix, waktu pembuatan di Windows): sisa file lama dibaca
   habis, lalu file baru dari awal. Pemotongan = ukuran < posisi baca: baca
   ulang dari awal. Saat dibuka hanya 10 MB terakhir dibaca, mulai di awal
   baris; "Load earlier" membaca 2 MB sebelumnya di thread latar.
3. **Memori terbatas.** Ring buffer `MAX_LINES = 200_000` dengan nomor urut
   (`seq: i64`) stabil; baris `Arc<str>` sehingga snapshot filter hanya
   menyalin pointer. Baris tanpa newline > 64 KB dipotong menjadi baris.
4. **Filter di thread latar dengan generasi.** Perubahan filter memulai job
   baru; hasil job lama dibuang. Baris baru (≤ 20 000) difilter inkremental
   di UI thread. Baris tanpa level yang bukan awal entri baru (tidak diawali
   stempel waktu) mewarisi level baris sebelumnya, jadi stack trace ikut
   entrinya. Baris yang level entrinya tidak diketahui selalu tampil.
5. **Tautan stack trace tanpa I/O di render.** Indeks nama file repository
   project aktif (+ root git yang memuat file log) dibangun sekali di thread
   latar (`RepoIndex`, maks 300 000 file, `.git`/`target` dilewati).
   Resolusi = kandidat bernama sama dengan sufiks komponen terpanjang yang
   cocok, seri → path terpendek. Yang tidak ter-resolve tetap teks biasa.
   Path absolut di luar repository tidak dijadikan tautan.
6. **Berhenti saat tab ditutup.** `TailHandle` men-set flag stop saat di-drop;
   state tab berbagi `Arc<Mutex<LogView>>`, jadi tail berhenti saat salinan
   terakhir (tab) hilang. Thread juga berhenti bila penerima channel ditutup.
7. **Sumber lain.** `open_stream(t, key, name, TailHandle::from_parts(rx,
   stop))` untuk log container Wave 7E memakai tab dan filter yang sama.
8. **ANSI dibuang**, tidak diwarnai (palet terminal 7B butuh parser SGR penuh).
9. **Sesi**: tab file disimpan sebagai path dan dibuka ulang; tab stream tidak
   disimpan.

## Konsekuensi

- Rotasi yang membuat file baru lebih besar dari posisi baca dalam satu
  interval tetap terdeteksi lewat identitas file; pada platform tanpa
  identitas hanya pemotongan yang terdeteksi.
- Pemotongan lalu penulisan ulang melebihi posisi lama dalam 500 ms tidak
  terdeteksi (isi baru dibaca mulai posisi lama).
- Mode Wrap memakai perkiraan tinggi monospace untuk virtualisasi.
