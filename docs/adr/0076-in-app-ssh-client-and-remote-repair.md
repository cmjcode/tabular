# ADR 0076: Klien SSH di dalam aplikasi dan repair di host lain

Tanggal: 2027-01-01 · Status: Diterima, diterapkan 2027-01-01

## Konteks

iPad tidak bisa menjalankan proses lain, jadi `git`, Claude Code, `ssh` dan shell lokal tidak
tersedia di sana. Merge & Fix/Repair (ADR 0075) butuh keempatnya. Pilihan yang diambil: iPad
menjalankannya di mesin dev lewat SSH, desktop tetap native.

## Keputusan

- **`russh` 0.67 dengan backend `ring` saja**, tanpa `aws-lc-rs`, sehingga build iOS tidak
  butuh toolchain C tambahan. Crate itu lulus kompilasi untuk `aarch64-apple-ios`. Dipakai
  terminal SSH dan repair di semua platform. Tunnel database dan file browser di desktop tetap
  memakai `ssh`/`sftp` sistem (ADR 0062).
- **Sesi terminal punya backend** (`tabular_base::terminal::session`): PTY lokal (`pty.rs`,
  desktop) atau kanal SSH (`tabular_core::ssh_client::shell`). Parser, layar dan UI sama.
- **Host key** disimpan di `<data dir>/ssh_known_hosts.json`. Host baru ditanyakan dengan sidik
  jari SHA-256. Kunci yang berubah ditolak tanpa tombol lanjut; pengguna harus memakai Forget
  Host Key. Ini berlaku walau profil memakai opsi longgar untuk tunnel.
- **Profil** memakai ulang `ssh_profiles`. Kunci privat bisa diimpor ke secret store
  (`ssh_profile:<id>:private_key`), karena iPad tidak punya `~/.ssh`. Passphrase ditanya
  setiap sambungan baru dan tidak disimpan. Pesan galat tidak memuat password, passphrase atau
  isi kunci.
- **Repair host** per repository (`repair_remote.rs`, `GitRepoStore::repair_hosts`): profil,
  folder clone, path Claude Code. Di desktop clone lokal tetap didahulukan, kecuali host itu
  ditandai untuk dipakai. Host dicek (folder, remote, perubahan belum di-commit, Claude Code)
  sebelum merge.
- **Yang dikirim ke host** hanya perintah git, prompt dan argumen Claude. Token provider dan
  askpass tidak pernah; `git pull` memakai kredensial host dengan `GIT_TERMINAL_PROMPT=0`.
  Prompt ditulis lewat stdin ke `~/.tabular/git_repair/`, hanya bisa dibaca pemiliknya.
- **tmux**: bila ada di host, Claude berjalan di `tmux new-session -A`. iOS memutus koneksi
  saat aplikasi di latar belakang; Reconnect menyambung lagi ke sesi yang sama.
- **Keyboard iPad** butuh perbaikan di `patches/winit` (Return/Tab, tombol keyboard fisik,
  tanda baca pintar); lihat `TABULAR_PATCHES.md`.
- **Tes** memakai server SSH di dalam proses tes (`ssh_client/test_server.rs`) yang benar-benar
  menjalankan git di `HOME` sementara, jadi CI tidak butuh server luar.

## Konsekuensi

- Dua jalur SSH hidup berdampingan di desktop. Memindahkan tunnel dan SFTP ke `russh` bisa
  membawanya ke iPad juga, tetapi itu pekerjaan terpisah.
- Belum ada: jump host, keyboard-interactive/2FA, ssh-agent, port dan agent forwarding.
- Jalur iPad sudah lulus kompilasi; keyboard dan sambungan di perangkat asli perlu diuji manual.
