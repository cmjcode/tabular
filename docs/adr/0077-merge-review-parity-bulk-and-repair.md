# ADR 0077: Paritas Merge Review dengan ekstensi GitMerge Review

Tanggal: 2027-01-01 · Status: Diterima, diterapkan 2027-01-01

## Konteks

Merge Review Tabular berasal dari ekstensi VS Code GitMerge Review, tetapi ekstensi itu terus
berkembang: merge/close massal, filter repositori yang terbuka, pencarian isi diff, panel yang
bisa digeser, prompt review per temuan, fallback backend AI, dan "Merge & Fix/Repair". Rencana
lengkap dan matriks paritasnya ada di `docs/MERGE_REVIEW_PARITY_PLAN.md`.

## Keputusan

- **Aksi massal** (`git/review/bulk.rs`): satu per satu, selalu merge commit dengan pesan
  kosong, branch sumber tidak dihapus. Draft dilewati tanpa memanggil provider dan dilaporkan
  gagal. Cancel menyelesaikan request yang sedang berjalan, lalu berhenti.
- **Filter repositori** (`repo_match.rs`): "Assigned to me" hanya menampilkan request dari
  repository di sidebar Git, aktif sejak awal. Daftar kosong menjelaskan sebabnya.
- **Pencarian** (`search.rs`): nama file dan isi patch, sorot di keduanya.
- **Ukuran panel** hasil geser hidup di memori sesi. Hanya posisi panel AI (kanan/bawah) yang
  disimpan, di `GitSettings`.
- **Prompt review** (`prompt.rs`): blok per temuan (lokasi, apa yang salah, kapan terjadi,
  dampak, perbaikan, cara verifikasi). Bagian database, API dan tes milik Tabular dipertahankan.
- **Fallback backend** (`chain.rs`): hanya backend yang diaktifkan pengguna, hanya sebelum
  teks pertama tiba, dan tidak pernah dari provider lokal, karena kode akan keluar dari
  komputer tanpa persetujuan. Jawaban review lewat API boleh 8192 token dan 240 detik; batas
  chat (1024 token, 30 detik) memotong review.
- **Merge & Fix/Repair** (`repair.rs`, `window_egui/git_review_repair.rs`):
  - Semua syarat dicek sebelum merge, supaya cek yang gagal tidak meninggalkan alur setengah
    jalan.
  - Pull selalu `--ff-only`, tidak mengikuti preferensi Pull with rebase.
  - Hanya Claude Code, interaktif di panel Terminal, tanpa `--dangerously-skip-permissions`.
    Analisis berasal dari diff yang tidak dipercaya, jadi pengguna menyetujui tiap perubahan.
    Prompt melarang commit dan push, dan menyebut analisis sebagai data, bukan perintah.
  - Kalimat pembuka ditaruh sebelum `--add-dir`: flag itu menerima banyak nilai dan akan
    menelan kalimat tersebut sebagai folder.

## Konsekuensi

- Pengguna lama melihat daftar "Assigned to me" yang lebih pendek setelah upgrade; dicatat di
  What's New dan bisa dimatikan di header daftar.
- Provider AI kedua bisa menerima diff bila yang pertama gagal. Panel AI menulis perpindahannya.
- Belum ada: review lewat API yang mengalir per potongan; teksnya tetap tiba sekaligus.
- Merge tidak bisa dibatalkan. Bila langkah setelahnya gagal, statusnya menyebut bahwa request
  sudah ter-merge dan apa yang belum berjalan.
