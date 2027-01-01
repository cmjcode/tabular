#!/bin/bash
# ==============================================================================
# Tabular Xcode Cargo Build Bridge
# ==============================================================================
# This script is called by Xcode's Run Script Phase to build the Rust binary
# for the selected SDK, architecture, and configuration, then copies the binary
# and dSYM into the Xcode build products folder for seamless archiving and
# App Store Connect upload.
# ==============================================================================

set -e

# Prepend standard cargo & toolchain paths
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APPLE_DIR="$(dirname "$SCRIPT_DIR")"
CLIENT_DIR="$(dirname "$APPLE_DIR")"
cd "$CLIENT_DIR"

echo "=================================================="
echo "🚀 [Tabular Xcode Bridge] Starting Cargo Build Phase"
echo "  Configuration : ${CONFIGURATION:-Release}"
echo "  Platform      : ${PLATFORM_NAME:-macosx}"
echo "  Architectures : ${ARCHS:-arm64}"
echo "  Action        : ${ACTION:-build}"
echo "  Built Products: ${BUILT_PRODUCTS_DIR:-dist}"
echo "=================================================="

# 1. Verify Rust & Cargo
if ! command -v cargo &>/dev/null; then
    echo "error: Cargo not found in PATH ($PATH). Please ensure Rust is installed." >&2
    exit 1
fi

# 2. Determine Rust target
RUST_TARGET=""
EXTRA_TARGET=""
case "${PLATFORM_NAME:-macosx}" in
    iphoneos)
        RUST_TARGET="aarch64-apple-ios"
        ;;
    iphonesimulator)
        if [[ "${ARCHS:-arm64}" == *"arm64"* ]]; then
            RUST_TARGET="aarch64-apple-ios-sim"
        else
            RUST_TARGET="x86_64-apple-ios"
        fi
        ;;
    macosx)
        if [[ "${ARCHS:-arm64}" == *"arm64"* && "${ARCHS:-arm64}" == *"x86_64"* ]]; then
            # Universal: kedua arsitektur dibangun lalu digabung dengan lipo.
            RUST_TARGET="aarch64-apple-darwin"
            EXTRA_TARGET="x86_64-apple-darwin"
        elif [[ "${ARCHS:-arm64}" == *"arm64"* ]]; then
            RUST_TARGET="aarch64-apple-darwin"
        else
            RUST_TARGET="x86_64-apple-darwin"
        fi
        ;;
    *)
        echo "warning: Unknown platform ${PLATFORM_NAME}, defaulting to host arch" >&2
        RUST_TARGET="aarch64-apple-darwin"
        ;;
esac

echo "🎯 Selected Rust Target: $RUST_TARGET $EXTRA_TARGET"

# 3. Run Cargo Build
CARGO_FLAGS="--target $RUST_TARGET --bin tabular"
if [ -n "$EXTRA_TARGET" ]; then
    CARGO_FLAGS="$CARGO_FLAGS --target $EXTRA_TARGET"
fi
BUILD_SUBDIR="release"

if [ "${CONFIGURATION}" = "Debug" ] && [ "${ACTION}" != "install" ]; then
    BUILD_SUBDIR="debug"
elif [ "${PLATFORM_NAME}" = "iphoneos" ]; then
    # Release + tabel nomor baris untuk dSYM (lihat Cargo.toml).
    BUILD_SUBDIR="ios-release"
    CARGO_FLAGS="$CARGO_FLAGS --profile ios-release"
else
    CARGO_FLAGS="$CARGO_FLAGS --release"
fi

echo "📦 Running: cargo build $CARGO_FLAGS"
cargo build $CARGO_FLAGS

SOURCE_BIN="$CLIENT_DIR/target/$RUST_TARGET/$BUILD_SUBDIR/tabular"
if [ ! -f "$SOURCE_BIN" ]; then
    echo "error: Compiled binary not found at $SOURCE_BIN" >&2
    exit 1
fi

if [ -n "$EXTRA_TARGET" ]; then
    UNIVERSAL_DIR="$CLIENT_DIR/target/universal-apple-darwin/$BUILD_SUBDIR"
    mkdir -p "$UNIVERSAL_DIR"
    lipo -create "$SOURCE_BIN" "$CLIENT_DIR/target/$EXTRA_TARGET/$BUILD_SUBDIR/tabular" \
        -output "$UNIVERSAL_DIR/tabular"
    SOURCE_BIN="$UNIVERSAL_DIR/tabular"
fi

# 4. Copy Binary to Xcode's Built Products Destination
if [ -n "$BUILT_PRODUCTS_DIR" ] && [ -n "$EXECUTABLE_PATH" ]; then
    DEST_BIN="$BUILT_PRODUCTS_DIR/$EXECUTABLE_PATH"
    echo "📋 Copying binary to $DEST_BIN"
    mkdir -p "$(dirname "$DEST_BIN")"
    cp "$SOURCE_BIN" "$DEST_BIN"
    chmod +x "$DEST_BIN"
    
    # 5. Generate dSYM for App Store Crash Symbolication
    if [ -n "$DWARF_DSYM_FOLDER_PATH" ] && [ -n "$DWARF_DSYM_FILE_NAME" ] && command -v dsymutil &>/dev/null; then
        echo "🔍 Generating dSYM at $DWARF_DSYM_FOLDER_PATH/$DWARF_DSYM_FILE_NAME"
        mkdir -p "$DWARF_DSYM_FOLDER_PATH"
        if [ -d "$SOURCE_BIN.dSYM" ]; then
            # Sudah dibuat cargo (split-debuginfo = packed); -L karena berupa symlink.
            rm -rf "${DWARF_DSYM_FOLDER_PATH:?}/$DWARF_DSYM_FILE_NAME"
            cp -RL "$SOURCE_BIN.dSYM" "$DWARF_DSYM_FOLDER_PATH/$DWARF_DSYM_FILE_NAME"
        else
            dsymutil "$SOURCE_BIN" -o "$DWARF_DSYM_FOLDER_PATH/$DWARF_DSYM_FILE_NAME" 2>/dev/null || true
        fi
    fi
    if [ "$BUILD_SUBDIR" = "ios-release" ]; then
        # Debuginfo ada di dSYM; nama fungsi tetap di biner untuk laporan crash.
        strip -S "$DEST_BIN"
    fi

    # 6. Copy application assets if present
    APP_DIR="$(dirname "$DEST_BIN")"
    if [[ "$PLATFORM_NAME" == "macosx" ]]; then
        APP_DIR="$(dirname "$APP_DIR")/Resources"
    fi
    mkdir -p "$APP_DIR"
    # Di iOS logo sudah tertanam di biner dan path relatif `assets/` tidak pernah
    # menunjuk ke bundle, jadi salinannya hanya memperbesar .ipa.
    if [ -d "$CLIENT_DIR/assets" ] && [[ "$PLATFORM_NAME" == "macosx" ]]; then
        cp -r "$CLIENT_DIR/assets" "$APP_DIR/assets" 2>/dev/null || true
        # Clean non-runtime design files & OS metadata
        find "$APP_DIR/assets" \( -name "*.afdesign" -o -name ".DS_Store" -o -name "._*" \) -delete 2>/dev/null || true
    fi

    # 7. Strip extended attributes (com.apple.quarantine, etc.) & .DS_Store from the app bundle
    # This prevents App Store Connect error 91109 (Invalid package contents: com.apple.quarantine)
    TARGET_APP_BUNDLE=""
    if [ -n "$BUILT_PRODUCTS_DIR" ] && [ -n "$WRAPPER_NAME" ] && [ -d "$BUILT_PRODUCTS_DIR/$WRAPPER_NAME" ]; then
        TARGET_APP_BUNDLE="$BUILT_PRODUCTS_DIR/$WRAPPER_NAME"
    elif [[ "$PLATFORM_NAME" == "macosx" ]]; then
        TARGET_APP_BUNDLE="$(dirname "$(dirname "$(dirname "$DEST_BIN")")")"
    else
        TARGET_APP_BUNDLE="$(dirname "$DEST_BIN")"
    fi

    if [ -n "$TARGET_APP_BUNDLE" ] && [ -d "$TARGET_APP_BUNDLE" ]; then
        echo "🧹 Sanitizing app bundle extended attributes & .DS_Store ($TARGET_APP_BUNDLE)..."
        xattr -cr "$TARGET_APP_BUNDLE" 2>/dev/null || true
        find "$TARGET_APP_BUNDLE" \( -name ".DS_Store" -o -name "._*" \) -delete 2>/dev/null || true
    fi
fi

echo "✅ [Tabular Xcode Bridge] Cargo build phase finished successfully!"

