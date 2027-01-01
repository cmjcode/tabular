#!/bin/bash
# ==============================================================================
# Tabular Xcode Archive & App Store Connect Publisher (CLI Helper)
# ==============================================================================
# Usage:
#   ./apple/scripts/publish_xcode.sh ios [archive|upload]
#   ./apple/scripts/publish_xcode.sh macos [archive|upload]
#   ./apple/scripts/publish_xcode.sh all
# ==============================================================================

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APPLE_DIR="$(dirname "$SCRIPT_DIR")"
CLIENT_DIR="$(dirname "$APPLE_DIR")"

cd "$CLIENT_DIR"

PLATFORM="${1:-ios}"
ACTION="${2:-upload}"

show_help() {
    echo "Usage: $0 [ios|macos|all] [archive|upload]"
    echo ""
    echo "Actions:"
    echo "  archive  - Build .xcarchive only (ready for Xcode Organizer)"
    echo "  upload   - Build .xcarchive, export .ipa / .pkg, and upload to App Store Connect"
    echo ""
}

if [ "$1" = "--help" ] || [ "$1" = "-h" ]; then
    show_help
    exit 0
fi

# Tiap platform punya satu jalur: build_ipad.sh dan build_mac.sh (nomor build naik
# sendiri, upload ke App Store Connect). Fungsi di sini hanya meneruskan.
archive_ios() {
    "$CLIENT_DIR/build_ipad.sh" archive
}

archive_macos() {
    "$CLIENT_DIR/build_mac.sh" archive
}

upload_ios() {
    "$CLIENT_DIR/build_ipad.sh" release
}

upload_macos() {
    "$CLIENT_DIR/build_mac.sh" release
}

case "$PLATFORM" in
    ios)
        if [ "$ACTION" = "archive" ]; then
            archive_ios
        else
            upload_ios
        fi
        ;;
    macos)
        if [ "$ACTION" = "archive" ]; then
            archive_macos
        else
            upload_macos
        fi
        ;;
    all)
        "$CLIENT_DIR/build.sh"
        ;;
    *)
        echo "Unknown platform: $PLATFORM"
        show_help
        exit 1
        ;;
esac

echo ""
echo "🎉 Process complete!"
