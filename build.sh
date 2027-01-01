#!/bin/bash
# ==============================================================================
# Rilis Tabular untuk iPhone/iPad dan Mac sekaligus ke App Store Connect.
# ==============================================================================
# Usage:
#   ./build.sh                    # bangun keduanya, lalu unggah keduanya
#   ./build.sh --bump patch       # sama, plus VERSION 2.2.0 -> 2.2.1
#   ./build.sh --skip-upload      # berhenti setelah .ipa dan .pkg jadi
#   ./build.sh --dry-run          # cetak langkah dan nomor versi saja
#   ./build.sh doctor             # periksa prasyarat dan isi .env
#
# Options:
#   --bump none|patch|minor|major   Naikkan versi marketing (file VERSION). Default: none
#   --build-number N                Pakai nomor build ini untuk keduanya
#   --skip-upload  --clean  --dry-run  -h, --help
#
# Kedua platform memakai versi dan nomor build yang sama. Unggahan baru dimulai
# setelah kedua paket jadi, supaya build yang gagal tidak menyisakan rilis setengah.
# .ipa itu satu berkas untuk iPhone dan iPad. Untuk satu platform saja: ./build_ipad.sh atau ./build_mac.sh.
#
# Kredensial dibaca kedua skrip itu dari .env di root repo (lihat .env.example).
# ==============================================================================

set -euo pipefail
cd "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

info() { echo -e "\033[0;34m==>\033[0m $*"; }
ok()   { echo -e "\033[0;32m==>\033[0m $*"; }
die()  { echo -e "\033[0;31mERROR:\033[0m $*" >&2; exit 1; }

COMMAND="release"
BUMP=""
BUILD_NUMBER=""
SKIP_UPLOAD=0
DRY_RUN=0
COMMON=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        doctor|release)  COMMAND="$1"; shift ;;
        --bump)          BUMP="${2:-}"; shift; shift || die "--bump needs a value" ;;
        --build-number)  BUILD_NUMBER="${2:-}"; shift; shift || die "--build-number needs a value" ;;
        --skip-upload)   SKIP_UPLOAD=1; shift ;;
        --clean)         COMMON+=(--clean); shift ;;
        --dry-run)       DRY_RUN=1; COMMON+=(--dry-run); shift ;;
        -h|--help)       awk 'NR == 1 { next } !/^#/ { exit } { sub(/^# ?/, ""); print }' build.sh; exit 0 ;;
        *)               die "Unknown argument: $1 (see --help)" ;;
    esac
done

doctor() {
    local failed=0
    info "iPhone and iPad"; ./build_ipad.sh doctor || failed=1
    info "Mac";             ./build_mac.sh doctor  || failed=1
    return $failed
}

if [[ "$COMMAND" == "doctor" ]]; then
    doctor || exit 1
    exit 0
fi
# Periksa keduanya dulu: jangan membangun satu jam lalu gagal di platform kedua.
if [[ $DRY_RUN -eq 0 ]]; then
    doctor || die "Prerequisites missing (see above). Nothing was built or uploaded."
fi

# Kenaikan versi hanya sekali, di skrip pertama; yang kedua membaca VERSION baru.
# Saat dry-run VERSION tidak ditulis, jadi keduanya perlu tahu.
FIRST_BUMP=(); SECOND_BUMP=(--bump none)
if [[ -n "$BUMP" ]]; then
    FIRST_BUMP=(--bump "$BUMP")
    [[ $DRY_RUN -eq 0 ]] || SECOND_BUMP=(--bump "$BUMP")
elif [[ $DRY_RUN -eq 1 ]]; then
    SECOND_BUMP=()
fi

if [[ -z "$BUILD_NUMBER" ]]; then
    NEXT="$(./build_ipad.sh next-version)"
    BUILD_NUMBER="${NEXT##*(}"; BUILD_NUMBER="${BUILD_NUMBER%)}"
fi
[[ "$BUILD_NUMBER" =~ ^[0-9]+$ ]] || die "Could not work out the next build number (got '$BUILD_NUMBER')"

info "Building both platforms with build number $BUILD_NUMBER"
./build_ipad.sh release --skip-upload --build-number "$BUILD_NUMBER" \
    ${FIRST_BUMP[@]+"${FIRST_BUMP[@]}"} ${COMMON[@]+"${COMMON[@]}"}
./build_mac.sh release --skip-upload --build-number "$BUILD_NUMBER" \
    ${SECOND_BUMP[@]+"${SECOND_BUMP[@]}"} ${COMMON[@]+"${COMMON[@]}"}

if [[ $SKIP_UPLOAD -eq 1 ]]; then
    ok "Both packages are ready. Upload them with ./build_ipad.sh upload and ./build_mac.sh upload"
    exit 0
fi

# Satu unggahan gagal tidak membatalkan yang lain; paketnya masih ada untuk diulang.
UPLOAD=(upload)
[[ $DRY_RUN -eq 0 ]] || UPLOAD+=(--dry-run)
FAILED=()
for script in build_ipad.sh build_mac.sh; do
    "./$script" "${UPLOAD[@]}" || FAILED+=("$script")
done
if [[ ${#FAILED[@]} -gt 0 ]]; then
    for script in "${FAILED[@]}"; do
        echo "  Retry without rebuilding: ./$script upload" >&2
    done
    die "Upload failed for: ${FAILED[*]}"
fi
[[ $DRY_RUN -eq 1 ]] || ok "Both builds (number $BUILD_NUMBER) are in App Store Connect"
