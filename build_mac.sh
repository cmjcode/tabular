#!/bin/bash
# ==============================================================================
# Tabular Mac (App Store): naikkan nomor build -> archive -> export .pkg -> upload ke
# App Store Connect (TestFlight).
# ==============================================================================
# Usage:
#   ./build_mac.sh                    # release: bump build, archive, export, upload
#   ./build_mac.sh --bump patch       # sama, plus VERSION 2.1.5 -> 2.1.6
#   ./build_mac.sh --dry-run          # cetak langkah dan nomor versi, tanpa build/upload
#   ./build_mac.sh doctor             # periksa prasyarat dan isi .env
#   ./build_mac.sh archive|export|upload|build|next-version
#
# Options:
#   --bump none|patch|minor|major   Naikkan versi marketing (file VERSION). Default: none
#   --build-number N                Pakai nomor build ini (harus > yang terakhir)
#   --skip-upload                   Berhenti setelah .pkg dibuat
#   --clean                         Hapus hasil build Mac sebelumnya dulu
#   --dry-run                       Tidak menjalankan build, upload, atau menulis file
#   -h, --help
#
# Nomor build selalu naik 1 dan dipakai bersama build_ipad.sh. Langkahnya ada di
# apple/scripts/appstore_release.sh. Untuk iPad dan Mac sekaligus: ./build.sh
#
# Binernya universal (Apple silicon dan Intel). Ini jalur Mac App Store; DMG untuk
# diunduh langsung tetap lewat `make bundle-macos`.
#
# Semua variabel dibaca dari .env di root repo (lihat .env.example). Nilai yang
# sudah ada di environment menang atas .env. Skrip ini tidak menyimpan secret.
# ==============================================================================

# shellcheck disable=SC2034  # dipakai appstore_release.sh
{
    APP_SCRIPT="build_mac.sh"
    APP_LABEL="Mac"
    APP_ENV_PREFIX="MAC"
    APP_COMMIT_SCOPE="build(mac)"
    APP_SCHEME="Tabular-macOS"
    APP_SDK="macosx"
    APP_DESTINATION="generic/platform=macOS"
    APP_RUST_TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
    APP_ARCHS="arm64 x86_64"
    APP_ARCHIVE_BINARY="Products/Applications/Tabular.app/Contents/MacOS/Tabular"
    APP_ARCHIVE_NAME="Tabular-Mac.xcarchive"
    APP_PACKAGE_EXT="pkg"
    APP_ALTOOL_TYPE="macos"
    APP_DIST_NAME="macos-store"
    APP_CACHE_NAME="tabular-mac-build"
}

# shellcheck source=apple/scripts/appstore_release.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/apple/scripts/appstore_release.sh"
appstore_main "$@"
