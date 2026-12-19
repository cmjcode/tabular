# ADR 0020: OAuth 2.0 authorization code, token disimpan di secret store, Copy as Code tanpa rahasia

Tanggal: 2026-12-19 · Status: Diterima, diterapkan di Wave 2E (`roadmap/wave-2e-auth-and-code-export`).

## Konteks

Roadmap §3.2 butir 3 meminta OAuth 2.0 authorization code + PKCE dengan callback loopback,
refresh otomatis, dan JWT RS256/ES256. Butir 9 meminta code export untuk semua jenis auth.

File collection (ditulis `http_collection::save_workspaces`) selama ini menyimpan auth apa
adanya. Token hasil sign-in browser dan refresh token berumur panjang; menaruhnya di file
collection berarti token ikut tersalin ke backup, sync, atau repo. "Copy as Code" juga
menulis token dan password apa adanya ke teks yang mudah dibagikan.

## Keputusan

1. **Alur headless** di `src/http_auth/oauth2_code.rs`: PKCE S256, URL authorize,
   validasi callback (path, `state`, `error_description`), tukar code, refresh. Listener
   hanya di alamat loopback, menerima satu callback valid, berhenti saat sukses, batal,
   atau 180 detik. Alur berjalan di thread latar (`window_egui/http_oauth_jobs.rs`).
2. **Refresh di `http_auth::execute`**: 30 detik sebelum kedaluwarsa dan sekali setelah
   401. Refresh gagal tidak mengirim request ("Sign in again"). Token baru kembali lewat
   `HttpClientResponse.oauth_update` dan ditulis ke tab atau ke folder/collection sumber
   auth warisan.
3. **Token di secret store**: refresh token adalah field rahasia (`secret_fields_mut`).
   Untuk file collection, refresh token dan access token grant authorization code diganti
   sentinel saat disimpan dan dipulihkan saat dimuat (`protect_oauth_tokens` /
   `restore_oauth_tokens`, nama secret `httpcol:<ws>:<scope>:<field>`). Rahasia lain di
   collection tidak diubah di wave ini.
4. **JWT RS*/ES*** lewat `ring` (sudah ada di tree lewat rustls). PEM diurai sendiri:
   PKCS#8 dan PKCS#1 RSA; SEC1 dan kunci terenkripsi ditolak dengan perintah konversi.
5. **Copy as Code tanpa rahasia secara bawaan**: `SecretMode::Placeholders` menulis
   `YOUR_...`; rahasia asli hanya dengan centang "Include secrets", dan kode selalu
   menyebut pilihan itu dalam komentar. Header bertanda tangan (AWS, OAuth 1.0) dihitung
   saat ekspor dengan komentar waktu tanda tangan dan kedaluwarsanya.

## Konsekuensi

- Collection yang disalin ke mesin lain tanpa `secrets.enc` kehilangan token sign-in;
  user cukup sign in lagi.
- Kode hasil ekspor dengan placeholder tidak langsung jalan sampai nilainya diisi.
- Digest/NTLM di JavaScript, Go, dan Rust tidak ditulis manual; komentar menyebut library.
