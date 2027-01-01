# Build dan rilis iPad dan iPhone

Satu berkas `.ipa` untuk kedua perangkat (`TARGETED_DEVICE_FAMILY = "1,2"`). App Store Connect
meminta tangkapan layar iPhone dan iPad, dan dukungan iPhone tidak bisa dicabut setelah terbit.

Satu project dan satu skrip: `Tabular.xcodeproj` (scheme `Tabular-iOS`, bundle
`id.tabular.database`, dipakai bersama target macOS) dan `build_ipad.sh`.

## Persiapan sekali saja

1. Pasang Xcode lengkap, buka sekali, lalu
   `sudo xcode-select -s /Applications/Xcode.app`.
2. `rustup target add aarch64-apple-ios`.
3. Salin bagian Apple dari `.env.example` ke `.env` dan isi. Disarankan API key App Store
   Connect (`ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_PATH`); alternatifnya `APPLE_ID` dan
   app-specific password. `.env` tidak pernah di-commit.
4. `./build_ipad.sh doctor` memeriksa semuanya tanpa membangun apa pun.

## Perintah

| Perintah | Hasil |
|---|---|
| `./build_ipad.sh` | nomor build +1, archive, export `.ipa`, unggah ke App Store Connect |
| `./build_ipad.sh --bump patch` | sama, plus versi 2.1.5 → 2.1.6 |
| `./build_ipad.sh --skip-upload` | berhenti setelah `.ipa` jadi |
| `./build_ipad.sh --dry-run` | cetak langkah dan nomor versi saja |
| `./build_ipad.sh build` | kompilasi tanpa signing (pemeriksaan cepat) |
| `./build_ipad.sh next-version` | versi dan nomor build berikutnya |

Target `make` yang setara: `build-ipad`, `archive-ipad`, `ipa-ipad`, `publish-ipad`,
`release-ipad`.

## Nomor versi

- Versi: berkas `VERSION`, diteruskan `scripts/sync-version.sh`.
- Nomor build: `apple/ios/BUILD_NUMBER`. Selalu naik, dan dibandingkan dengan build terakhir
  di App Store Connect bila API key tersedia. Commit berkas ini setelah unggah.
- `sync-version.sh` dan `generate_project.py` tidak pernah menurunkan nomor itu.

## Isi paket

- Arsip memakai profil Cargo `ios-release`: dSYM memuat nomor baris, biner tetap ramping.
- `apple/ios/PrivacyInfo.xcprivacy` menyatakan API "required reason" yang dipakai. Tambah
  entri bila dependensi baru memakai kategori lain.
- Di disk exFAT/SMB hasil build pindah ke `~/Library/Caches/tabular-ipad-build`, karena berkas
  `._*` di sana membuat App Store Connect menolak paket.

Uji perangkat sebelum rilis: `docs/app-review-qa.md`.

## Project lama

`ios/Xcode/TabulariOS` dan `build_runner_ipad.sh` (bundle `id.tabular.database.ios`) tidak
dipakai lagi untuk rilis.
