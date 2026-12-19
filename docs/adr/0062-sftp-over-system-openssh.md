# ADR 0062: Browser file SSH/SFTP memakai klien OpenSSH sistem

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19 (Wave 7I)

## Konteks

Koneksi database dengan SSH tunnel sudah menyimpan host, port, user, cara autentikasi
(kunci atau password), jump host dan kebijakan host key. User ingin menelusuri, mengunduh,
mengunggah dan menyunting file di host itu (log, konfigurasi, dump) dan membuka shell SSH
tanpa memasukkan kredensial lagi. Tunnel menjalankan `ssh` sistem (`src/ssh_tunnel.rs`),
password lewat `sshpass -e` dengan `SSHPASS` di environment proses anak.

## Keputusan

1. **Tidak ada stack SSH kedua.** `src/sftp/` menjalankan `sftp -b -` (perintah lewat stdin)
   dan terminal SSH menjalankan `ssh -t`, keduanya dengan opsi dari
   `ssh_tunnel::common_ssh_options`, yang juga dipakai `build_ssh_args` milik tunnel. Jump
   host, port non-22, kunci, agent dan host key berperilaku sama dengan tunnel yang sudah
   dipercaya user. `russh`/`ssh2` ditolak: perilaku host key dan agent yang berbeda.
2. **Password hanya di env anak.** `sshpass -e` + `SSHPASS`; tidak di argumen, log
   (`SshProgram` dan `LaunchSpec` mencetak nama env saja), file, AI maupun Engram.
3. **Listing dengan `ls -lna`.** Dengan `-n` klien `sftp` memformat sendiri setiap entri,
   jadi format tidak bergantung pada server; parser tetap menerima longname GNU, BusyBox dan
   macOS. `LC_ALL=C` di proses batch.
4. **Quoting batch:** path dalam kutip ganda dengan `\` dan `"` di-escape; glob di dalam
   kutip literal; awalan `-` menjadi `./-`; nama berisi baris baru ditolak.
5. **Penulisan selalu dikonfirmasi** (unggah, hapus, ganti nama), koneksi Production
   memakai banner dan tombol merah. Kebijakan host key tetap milik koneksi.
6. **Save back dengan cek konflik.** File yang dibuka disalin ke
   `<data dir>/sftp_cache/<connection id>/`. Menyimpan di File Viewer menanyakan "Upload
   changes?"; unggah ditolak bila ukuran atau waktu ubah file di server berbeda dari saat
   dibuka (resolusi menit milik `ls -l`).
7. **Jendela, bukan tab.** Listing bersifat sementara dan tidak dipulihkan setelah restart.

## Konsekuensi

- Butuh `sftp` (dan `sshpass` untuk autentikasi password) di PATH, sama seperti tunnel.
- Perubahan di server dalam menit yang sama dengan ukuran yang sama tidak terdeteksi.
- Server tanpa subsistem SFTP tidak didukung (fallback SCP ditunda).
- Desktop saja.
