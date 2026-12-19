# ADR 0071: Environments Matrix per project (Wave 7H)

Tanggal: 2026-12-19 · Status: Diterima

## Konteks

Roadmap §4 baris 8: bandingkan `.env` antar environment dan deteksi kunci
hilang, menyatukan variabel SQL, API, dan test. Variabel project
(`Project::environments`) dan file `.env*` di repository hidup terpisah;
banyak nilainya secret.

## Keputusan

1. **Headless `src/env_matrix/`**: `collect`, `matrix`, `committed`, `write`;
   UI `window_egui/env_matrix_ui.rs` (tab khusus `env_matrix_state`).
2. **Satu kolom per sumber**: tiap environment project dan tiap file `.env*`
   (environment dari `repo_setup::env_files::environment_for_path`).
   Template (`.env.example`, `.sample`, `.template`, `.dist`, `.defaults`,
   `.tpl`) menjadi kolom "Expected", bukan environment.
3. **Sidik, bukan nilai.** Nilai dibandingkan lewat 16 byte pertama
   SHA-256(garam sesi || nilai). Matriks tidak menyimpan nilai secret;
   pratinjau hanya untuk nilai biasa (120 karakter). Kunci yang secret di satu
   sumber dianggap secret di semua sel.
4. **Reveal per sel** dibaca di thread latar (keychain atau file) dan hilang
   setelah 30 detik atau saat dimuat ulang.
5. **Temuan**: `MissingIn` (dibanding environment project lain, template, atau
   file lain di repo yang sama), `EmptyValue`, `SameValueAcrossProdAndDev`
   (secret), `SecretInPlainFile` untuk file yang dilacak git
   (`git ls-files`, bukan `.gitignore`).
6. **Tulis hanya ke environment project** lewat trait `SecretStore`
   (aplikasi: `crate::secrets`). Secret ditulis lebih dulu; gagal → project
   tidak berubah dan error ditampilkan. File `.env` repository tidak pernah
   ditulis. Project bersama yang read-only menolak perubahan.
7. **Sesi** hanya menyimpan id project.

## Konsekuensi

- Kunci dicocokkan tanpa membedakan huruf besar/kecil; dua kunci Linux yang
  hanya berbeda huruf menjadi satu baris.
- File `.env` yang di-stage tetapi belum pernah di-commit juga ditandai.
