#!/bin/bash
# ==============================================================================
# Tabular iPad: naikkan nomor build -> archive -> export .ipa -> upload ke
# App Store Connect (TestFlight).
# ==============================================================================
# Usage:
#   ./build_ipad.sh                    # release: bump build, archive, export, upload
#   ./build_ipad.sh --bump patch       # sama, plus VERSION 2.1.5 -> 2.1.6
#   ./build_ipad.sh --dry-run          # cetak langkah dan nomor versi, tanpa build/upload
#   ./build_ipad.sh doctor             # periksa prasyarat dan isi .env
#   ./build_ipad.sh archive|export|upload|build|next-version
#
# Options:
#   --bump none|patch|minor|major   Naikkan versi marketing (file VERSION). Default: none
#   --build-number N                Pakai nomor build ini (harus > yang terakhir)
#   --skip-upload                   Berhenti setelah .ipa dibuat
#   --clean                         Hapus hasil build iPad sebelumnya dulu
#   --dry-run                       Tidak menjalankan build, upload, atau menulis file
#   -h, --help
#
# Nomor build selalu naik 1 dan dipakai bersama build_mac.sh. Langkahnya ada di
# apple/scripts/appstore_release.sh. Untuk iPad dan Mac sekaligus: ./build.sh
#
# Semua variabel dibaca dari .env di root repo (lihat .env.example). Nilai yang
# sudah ada di environment menang atas .env. Skrip ini tidak menyimpan secret.
# ==============================================================================

# shellcheck disable=SC2034  # dipakai appstore_release.sh
{
    APP_SCRIPT="build_ipad.sh"
    APP_LABEL="iPad and iPhone"
    APP_ENV_PREFIX="IPAD"
    APP_COMMIT_SCOPE="build(ipad)"
    APP_SCHEME="Tabular-iOS"
    APP_SDK="iphoneos"
    APP_DESTINATION="generic/platform=iOS"
    APP_RUST_TARGETS="aarch64-apple-ios"
    APP_ARCHIVE_NAME="Tabular-iPad.xcarchive"
    APP_PACKAGE_EXT="ipa"
    APP_ALTOOL_TYPE="ios"
    APP_DIST_NAME="ios"
    APP_CACHE_NAME="tabular-ipad-build"
}

# shellcheck source=apple/scripts/appstore_release.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/apple/scripts/appstore_release.sh"
appstore_main "$@"
