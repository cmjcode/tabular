# ADR 0075: Tunnel SSH di dalam proses untuk iPad

Tanggal: 2027-01-01 · Status: Diterima dan dikerjakan

## Konteks

Tunnel SSH Tabular menjalankan program `ssh`/`sshpass` (`ssh_tunnel.rs`). iPadOS
tidak mengizinkan proses anak, jadi di iPad fitur ini mati dan dialog koneksi
mengatakannya (`platform_caps`, `Capability::SshTunnel`). Banyak database hanya
bisa dijangkau lewat bastion; penggantinya saat ini hanya VPN.

## Pilihan

| | Kelebihan | Kekurangan |
|---|---|---|
| **A. `russh`** (Rust murni, async tokio) | Cocok dengan runtime tunggal kita; backend `ring` atau `aws-lc-rs`, keduanya sudah ada di `Cargo.lock` | Menambah banyak crate kripto; belum 1.0 |
| B. `ssh2` (libssh2) | Matang, lisensi MIT/Apache-2.0 | Kode C dan OpenSSL yang harus dibangun untuk iOS; API sinkron |
| C. Tidak ada tunnel, sarankan VPN | Tanpa biaya | Fitur inti tetap tidak ada di iPad |

## Usulan

Pilihan A, dengan batas berikut:

1. **Hanya dipakai bila `!has(SpawnProcess)`.** Desktop tetap memakai OpenSSH,
   termasuk `~/.ssh/config`, agent, dan kunci perangkat keras. Dependensinya di
   bawah `[target.'cfg(any(target_os = "ios", target_os = "android"))']` supaya
   biner desktop tidak berubah.
2. **Satu pintu.** `ensure_tunnel`, `shutdown_*`, `tunnel_state_by_id`, dan
   `cleanup_idle_tunnels` tetap tanda tangannya; yang berbeda hanya isi registry
   (proses anak atau task tokio). `pool.rs` tidak tahu bedanya.
3. **Listener hanya di `127.0.0.1`** dengan port dari OS; tiap koneksi masuk
   dibuka sebagai channel `direct-tcpip` ke host database.
4. **Autentikasi:** password dan kunci privat Ed25519, ECDSA, RSA (SHA-2),
   termasuk yang berpassphrase. Kunci dipilih lewat document picker lalu
   disimpan di keychain (`secrets.rs`), bukan sebagai path di sandbox.
5. **Kunci host diperiksa.** Kunci pertama ditampilkan sebagai sidik jari
   SHA-256 untuk disetujui dan disimpan per koneksi; kunci yang berubah
   menghentikan koneksi. `ssh_accept_unknown_host_keys` melewati pertanyaan
   pertama saja, bukan kunci yang berubah. Ini lebih ketat daripada desktop,
   yang memakai `StrictHostKeyChecking=no` bila opsi itu aktif.
6. **Jump host** (`ssh_jump_host`): sesi kedua di atas channel `direct-tcpip`
   sesi pertama. Dikerjakan setelah tunnel satu lompatan stabil.
7. **Latar belakang:** iPadOS memutus socket saat aplikasi ditangguhkan. Tunnel
   ditandai mati saat kembali aktif dan dibuka ulang pada query berikutnya.

## Yang diketahui tentang `russh`

Diperiksa di crates.io pada 2027-01-01, tanpa dikompilasi di repo ini:

- Versi 0.67.1, lisensi Apache-2.0, Rust minimum 1.89.
- Memakai `curve25519-dalek` 5, sedangkan `crypto_box` kita masih di 4.1.3, jadi
  dua versi akan terpasang. `bans.multiple-versions` saat ini "warn", sehingga
  `cargo deny` tidak gagal karena itu.
- Kripto lama (3DES, CBC, DSA, SHA-1) ada di balik fitur dan tidak diaktifkan.

## Yang harus dijawab sebelum diterima

- Ukuran `.ipa` sebelum dan sesudah; usul batas: kurang dari 3 MB.
- `cargo deny` dan `cargo audit` bersih dengan fitur yang dipilih.
- Uji terhadap `sshd` sungguhan di CI (job `drivers`), termasuk kunci host yang
  berubah dan server yang memutus koneksi.
- Jawaban kepatuhan ekspor (`ITSAppUsesNonExemptEncryption`) ditinjau ulang,
  karena SSH menambah kripto di luar TLS sistem.

## Akibat bila diterima

- Dua implementasi tunnel harus dirawat; perilakunya dijaga satu set tes bersama.
- Tambahan perkiraan: satu modul headless di `tabular-core`, dialog sidik jari
  host, dan impor kunci. Tanpa perubahan pada driver.

## Pelaksanaan (2027-01-01)

Kode: `crates/tabular-core/src/ssh_native.rs` (sesi dan penerusan), `ssh_host_keys.rs` (kunci host
yang dipercaya), `src/window_egui/ssh_tunnel_ui.rs` (impor kunci, dialog sidik jari).

Yang berbeda dari usulan:

- **Kunci host disimpan per `host:port`**, bukan per koneksi (`<data dir>/ssh_known_hosts.json`),
  supaya bastion yang dipakai sepuluh koneksi cukup disetujui sekali.
- **Persetujuan tidak menahan percobaan sambung.** Kunci baru menggagalkan percobaan itu, dialog
  muncul, dan koneksi dicoba ulang setelah disetujui. Menunggu jawaban akan menabrak batas waktu pool.
- **Kunci yang berubah** menghentikan koneksi; menggantinya butuh tombol terpisah di dialog merah.
- **Jump host langsung ikut**, termasuk beberapa lompatan dipisah koma.
- **Latar belakang:** saat aktif lagi server ditanya dulu (3 detik); hanya tunnel yang tidak
  menjawab yang ditutup.
- RSA dengan SHA-1 ditolak. Keyboard-interactive dijawab hanya untuk satu pertanyaan password.
- Kunci PKCS#8 terenkripsi dengan PBKDF2-SHA1 (bawaan `ssh-keygen -m PKCS8` di macOS) tidak bisa
  dibuka; pesannya menyarankan `ssh-keygen -p`.
- **Penulisan ke server lewat task sendiri** (`Duplex` di `ssh_native.rs`). Loop `russh` 0.67 tidak
  membaca selama `write_all`; terhadap server yang juga berbasis `russh`, beberapa koneksi besar dua
  arah bisa saling menunggu selamanya. OpenSSH tidak terkena.

Jawaban atas pertanyaan di atas:

- `cargo deny`: `russh` tidak menambah temuan.
- Uji `sshd` sungguhan: `TABULAR_TEST_SSHD=1 cargo test -p tabular-core --lib ssh_native`. Tes lain
  memakai server `russh` lokal dan selalu berjalan, termasuk kunci host berubah dan server putus.
- **Belum:** ukuran `.ipa` (butuh Xcode) dan peninjauan `ITSAppUsesNonExemptEncryption`.
