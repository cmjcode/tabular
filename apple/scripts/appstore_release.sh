#!/bin/bash
# ==============================================================================
# Jalur rilis App Store Connect yang dipakai bersama build_ipad.sh dan build_mac.sh.
# Bukan untuk dijalankan langsung.
#
# Pemanggil mengisi variabel APP_* (lihat build_mac.sh), lalu `source` berkas ini dan
# memanggil `appstore_main "$@"`.
#
# Nomor build (CFBundleVersion) selalu naik 1 tiap archive: nilai terbesar dari
# apple/ios/BUILD_NUMBER (dipakai bersama iPad dan Mac), CURRENT_PROJECT_VERSION di
# project Xcode, dan build terakhir di App Store Connect (bila API key ada), ditambah 1.
# Nomor itu dikirim ke xcodebuild sebagai override, jadi project.pbxproj tidak diubah.
# ==============================================================================

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

# Nilai <APP_ENV_PREFIX>_<nama> dari environment/.env, mis. IPAD_SCHEME atau MAC_SCHEME.
setting() { # setting <nama> <default>
    local name="${APP_ENV_PREFIX}_$1"
    echo "${!name:-$2}"
}

RED='\033[0;31m'; GREEN='\033[0;32m'; BLUE='\033[0;34m'; YELLOW='\033[1;33m'; NC='\033[0m'
info()    { echo -e "${BLUE}==>${NC} $*"; }
ok()      { echo -e "${GREEN}==>${NC} $*"; }
warn()    { echo -e "${YELLOW}WARNING:${NC} $*" >&2; }
die()     { echo -e "${RED}ERROR:${NC} $*" >&2; exit 1; }

# --- .env ---------------------------------------------------------------------
# Parser sendiri (bukan `source`): .env tidak dieksekusi sebagai shell, dan
# variabel yang sudah di-export pemanggil tidak ditimpa.
load_env_file() {
    local file="$1" line key value
    while IFS= read -r line || [[ -n "$line" ]]; do
        line="${line%$'\r'}"
        [[ "$line" =~ ^[[:space:]]*(#|$) ]] && continue
        line="${line#"${line%%[![:space:]]*}"}"
        line="${line#export }"
        [[ "$line" == *=* ]] || continue
        key="${line%%=*}"
        key="${key%"${key##*[![:space:]]}"}"
        [[ "$key" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || continue
        value="${line#*=}"
        value="${value#"${value%%[![:space:]]*}"}"
        value="${value%"${value##*[![:space:]]}"}"
        if [[ "$value" == \"*\" && ${#value} -ge 2 ]]; then
            value="${value:1:${#value}-2}"
        elif [[ "$value" == \'*\' && ${#value} -ge 2 ]]; then
            value="${value:1:${#value}-2}"
        else
            value="${value%%[[:space:]]#*}"
            value="${value%"${value##*[![:space:]]}"}"
        fi
        if [[ -z "${!key+x}" ]]; then
            export "$key=$value"
        fi
    done < "$file"
}

ENV_FILE=""
for candidate in "$ROOT_DIR/.env" "$ROOT_DIR/../.env"; do
    if [[ -f "$candidate" ]]; then ENV_FILE="$candidate"; break; fi
done
[[ -n "$ENV_FILE" ]] && load_env_file "$ENV_FILE"

# --- Konfigurasi (semua bisa diatur dari .env) ----------------------------------
XCODE_PROJECT="$(setting XCODE_PROJECT Tabular.xcodeproj)"
SCHEME="$(setting SCHEME "$APP_SCHEME")"
CONFIGURATION="$(setting CONFIGURATION Release)"
BUILD_NUMBER_FILE="$(setting BUILD_NUMBER_FILE apple/ios/BUILD_NUMBER)"
TEAM_ID="${APPLE_TEAM_ID:-}"
BUNDLE_ID_OVERRIDE="$(setting BUNDLE_ID "")"
ASC_KEY_ID="${ASC_KEY_ID:-}"
ASC_ISSUER_ID="${ASC_ISSUER_ID:-}"
ASC_KEY_PATH="${ASC_KEY_PATH:-}"
ASC_KEY_PATH="${ASC_KEY_PATH/#\~/$HOME}"

# Hasil build tidak boleh di volume non-APFS/HFS (exFAT, SMB): codesign menyimpan
# xattr sebagai file `._*` di sana dan App Store Connect menolak paketnya.
default_out_dir() {
    local mount_point fs
    mount_point="$(df -P "$ROOT_DIR" | awk 'NR == 2 { for (i = 6; i <= NF; i++) printf "%s%s", (i > 6 ? " " : ""), $i }')"
    fs="$(mount | awk -v mp=" on $mount_point (" '{ i = index($0, mp) } i { rest = substr($0, i + length(mp)); sub(/[,)].*/, "", rest); print rest; exit }')"
    case "$fs" in
        apfs|hfs) echo "$ROOT_DIR/dist/$APP_DIST_NAME" ;;
        *)        echo "$HOME/Library/Caches/$APP_CACHE_NAME" ;;
    esac
}
OUT_DIR="$(setting BUILD_DIR "$(default_out_dir)")"
OUT_DIR="${OUT_DIR/#\~/$HOME}"
ARCHIVE_PATH="$OUT_DIR/$APP_ARCHIVE_NAME"
EXPORT_DIR="$OUT_DIR/export"
EXPORT_PLIST="$OUT_DIR/ExportOptions.plist"

run() {
    if [[ $DRY_RUN -eq 1 ]]; then
        echo "  [dry-run] $*"
    else
        "$@"
    fi
}

auth_mode() {
    if [[ -n "$ASC_KEY_ID" && -n "$ASC_ISSUER_ID" && -n "$ASC_KEY_PATH" ]]; then
        echo "api-key"
    elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_PASSWORD:-}" ]]; then
        echo "apple-id"
    else
        echo "none"
    fi
}

# --- Prasyarat ------------------------------------------------------------------
doctor() {
    local problems=0
    check() { # check <ok?> <pesan ok> <pesan gagal>
        if [[ "$1" -eq 0 ]]; then ok "$2"; else echo -e "${RED}  x${NC} $3" >&2; problems=$((problems + 1)); fi
    }

    [[ -n "$ENV_FILE" ]]; check $? ".env: $ENV_FILE" ".env not found in $ROOT_DIR (copy .env.example and fill the Apple section)"

    xcodebuild -version >/dev/null 2>&1
    check $? "Xcode: $(xcodebuild -version 2>/dev/null | tr '\n' ' ')" \
        "Full Xcode is required (only Command Line Tools found). Install Xcode, then: sudo xcode-select -s /Applications/Xcode.app"

    command -v cargo >/dev/null 2>&1; check $? "cargo: $(cargo --version 2>/dev/null)" "cargo not found (install Rust via rustup)"
    command -v python3 >/dev/null 2>&1; check $? "python3 found" "python3 not found"

    if command -v rustup >/dev/null 2>&1; then
        local installed target
        installed="$(rustup target list --installed 2>/dev/null)"
        for target in $APP_RUST_TARGETS; do
            grep -qx "$target" <<< "$installed"
            check $? "Rust target $target installed" "Rust target missing: rustup target add $target"
        done
    fi

    [[ -e "$XCODE_PROJECT" ]]; check $? "Xcode project: $XCODE_PROJECT (scheme $SCHEME)" "Xcode project not found: $XCODE_PROJECT"
    [[ -n "$TEAM_ID" ]]; check $? "APPLE_TEAM_ID set" "APPLE_TEAM_ID is empty"

    case "$(auth_mode)" in
        api-key)
            [[ -f "$ASC_KEY_PATH" ]]
            check $? "Upload auth: App Store Connect API key $ASC_KEY_ID" "ASC_KEY_PATH does not exist: $ASC_KEY_PATH"
            ;;
        apple-id)
            ok "Upload auth: Apple ID + app-specific password (signing needs the account signed in to Xcode)"
            ;;
        none)
            check 1 "" "No upload credentials: set ASC_KEY_ID + ASC_ISSUER_ID + ASC_KEY_PATH, or APPLE_ID + APPLE_PASSWORD"
            ;;
    esac

    info "Build output: $OUT_DIR"
    return $problems
}

require_ready() {
    if ! doctor; then
        die "Prerequisites missing (see above). Nothing was built or uploaded."
    fi
}

# --- Versi ----------------------------------------------------------------------
read_marketing_version() {
    [[ -f VERSION ]] || die "VERSION file not found"
    local v
    v="$(tr -d '[:space:]' < VERSION)"; v="${v#v}"
    [[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "VERSION must be X.Y.Z for the App Store, found '$v'"
    echo "$v"
}

bumped_version() { # bumped_version <versi> <none|patch|minor|major>
    local major minor patch
    IFS=. read -r major minor patch <<< "$1"
    case "$2" in
        patch) patch=$((patch + 1)) ;;
        minor) minor=$((minor + 1)); patch=0 ;;
        major) major=$((major + 1)); minor=0; patch=0 ;;
    esac
    echo "$major.$minor.$patch"
}

project_build_number() {
    local pbx="$XCODE_PROJECT/project.pbxproj"
    [[ -f "$pbx" ]] || { echo 0; return; }
    { grep -Eo 'CURRENT_PROJECT_VERSION = [0-9]+' "$pbx" || true; } | awk '{ if ($3 > m) m = $3 } END { print m + 0 }'
}

stored_build_number() {
    local n=0
    if [[ -f "$BUILD_NUMBER_FILE" ]]; then
        n="$(tr -d '[:space:]' < "$BUILD_NUMBER_FILE")"
        [[ "$n" =~ ^[0-9]+$ ]] || die "$BUILD_NUMBER_FILE must hold one integer, found '$n'"
    fi
    echo "$n"
}

bundle_id() {
    if [[ -n "$BUNDLE_ID_OVERRIDE" ]]; then echo "$BUNDLE_ID_OVERRIDE"; return; fi
    local pbx="$XCODE_PROJECT/project.pbxproj"
    # Blok build settings yang memakai SDKROOT platform ini.
    awk -v sdk="SDKROOT = $APP_SDK;" '
        /buildSettings = \{/ { inside = 1; id = ""; found = 0 }
        inside && /PRODUCT_BUNDLE_IDENTIFIER = / { id = $3; gsub(/[";]/, "", id) }
        inside && index($0, sdk) { found = 1 }
        inside && /^[[:space:]]*\};/ { if (found && id != "") { print id; exit } inside = 0 }
    ' "$pbx" 2>/dev/null || true
}

# Build terakhir di App Store Connect. Mencetak 0 bila tidak bisa ditanya
# (tanpa API key, offline, app belum ada); itu bukan kegagalan.
asc_latest_build_number() {
    [[ "$(auth_mode)" == "api-key" && -f "$ASC_KEY_PATH" ]] || { echo 0; return; }
    local bid; bid="$(bundle_id)"
    [[ -n "$bid" ]] || { echo 0; return; }
    ASC_KEY_ID="$ASC_KEY_ID" ASC_ISSUER_ID="$ASC_ISSUER_ID" ASC_KEY_PATH="$ASC_KEY_PATH" ASC_BUNDLE_ID="$bid" \
    python3 - << 'PY' || echo 0
import base64, json, os, subprocess, sys, time, urllib.parse, urllib.request

def b64(raw):
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()

def der_to_raw(der):
    # ECDSA DER (SEQUENCE { INTEGER r, INTEGER s }) -> r||s 64 byte untuk JWS ES256.
    assert der[0] == 0x30
    i = 2 if der[1] < 0x80 else 2 + (der[1] & 0x7F)
    out = b""
    for _ in range(2):
        assert der[i] == 0x02
        n = der[i + 1]
        out += der[i + 2:i + 2 + n].lstrip(b"\x00").rjust(32, b"\x00")
        i += 2 + n
    return out

def token():
    now = int(time.time())
    head = b64(json.dumps({"alg": "ES256", "kid": os.environ["ASC_KEY_ID"], "typ": "JWT"}).encode())
    body = b64(json.dumps({"iss": os.environ["ASC_ISSUER_ID"], "iat": now, "exp": now + 600,
                           "aud": "appstoreconnect-v1"}).encode())
    signing_input = f"{head}.{body}".encode()
    der = subprocess.run(["openssl", "dgst", "-sha256", "-sign", os.environ["ASC_KEY_PATH"]],
                         input=signing_input, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         check=True).stdout
    return f"{head}.{body}.{b64(der_to_raw(der))}"

def get(path, params, jwt):
    url = "https://api.appstoreconnect.apple.com" + path + "?" + urllib.parse.urlencode(params)
    req = urllib.request.Request(url, headers={"Authorization": "Bearer " + jwt})
    with urllib.request.urlopen(req, timeout=20) as resp:
        return json.load(resp)

try:
    jwt = token()
    bundle = os.environ["ASC_BUNDLE_ID"]
    apps = get("/v1/apps", {"filter[bundleId]": bundle, "fields[apps]": "bundleId", "limit": 50}, jwt)
    # Filter bundleId cocok sebagai awalan, jadi pilih yang persis sama.
    app_id = next((a["id"] for a in apps.get("data", []) if a["attributes"]["bundleId"] == bundle), None)
    if not app_id:
        print(0)
        sys.exit(0)
    builds = get("/v1/builds", {"filter[app]": app_id, "sort": "-uploadedDate",
                                "fields[builds]": "version", "limit": 50}, jwt)
    numbers = [int(b["attributes"]["version"]) for b in builds.get("data", [])
               if str(b["attributes"].get("version", "")).isdigit()]
    print(max(numbers) if numbers else 0)
except Exception as err:  # noqa: BLE001 - apa pun yang gagal, pakai penghitung lokal
    print(f"WARNING: could not read the latest build from App Store Connect ({err})", file=sys.stderr)
    print(0)
PY
}

next_build_number() {
    if [[ -n "$FORCED_BUILD_NUMBER" ]]; then echo "$FORCED_BUILD_NUMBER"; return; fi
    local stored project remote max
    stored="$(stored_build_number)"
    project="$(project_build_number)"
    remote="$(asc_latest_build_number | tail -n 1)"
    [[ "$remote" =~ ^[0-9]+$ ]] || remote=0
    max=$stored
    (( project > max )) && max=$project
    (( remote > max )) && max=$remote
    echo $((max + 1))
}

# --- Langkah build ----------------------------------------------------------------
xcode_auth_args() {
    # Dengan API key, signing otomatis jalan tanpa akun yang login di Xcode.
    if [[ "$(auth_mode)" == "api-key" ]]; then
        printf '%s\n' -authenticationKeyPath "$ASC_KEY_PATH" \
            -authenticationKeyID "$ASC_KEY_ID" -authenticationKeyIssuerID "$ASC_ISSUER_ID"
    fi
}

# Buang file metadata yang membuat App Store Connect menolak paket (error 91109
# dan "Invalid package contents"): AppleDouble `._*`, .DS_Store, xattr karantina.
sanitize_bundle() {
    local path="$1"
    [[ -d "$path" ]] || return 0
    find "$path" \( -name '._*' -o -name '.DS_Store' \) -delete 2>/dev/null || true
    xattr -cr "$path" 2>/dev/null || true
}

prepare_rust() {
    if command -v rustup >/dev/null 2>&1; then
        # Daftar target sengaja dipecah per kata.
        # shellcheck disable=SC2086
        run rustup target add $APP_RUST_TARGETS
    fi
}

xcode_settings() { # xcode_settings <versi> <build>
    printf '%s\n' "MARKETING_VERSION=$1" "CURRENT_PROJECT_VERSION=$2" "DEVELOPMENT_TEAM=$TEAM_ID"
    [[ -n "$BUNDLE_ID_OVERRIDE" ]] && printf '%s\n' "PRODUCT_BUNDLE_IDENTIFIER=$BUNDLE_ID_OVERRIDE"
    return 0
}

do_build_check() {
    local version="$1" build="$2"
    info "Compiling $SCHEME for $APP_LABEL (unsigned check)"
    prepare_rust
    local settings=()
    while IFS= read -r s; do settings+=("$s"); done < <(xcode_settings "$version" "$build")
    run xcodebuild build -project "$XCODE_PROJECT" -scheme "$SCHEME" -configuration "$CONFIGURATION" \
        -destination "$APP_DESTINATION" "${settings[@]}" CODE_SIGNING_ALLOWED=NO
}

# Pastikan biner di arsip memuat semua arsitektur yang dijanjikan.
check_architectures() {
    [[ -n "${APP_ARCHIVE_BINARY:-}" ]] || return 0
    local binary="$ARCHIVE_PATH/$APP_ARCHIVE_BINARY" archs arch
    [[ -f "$binary" ]] || die "Archive has no binary at $binary"
    archs=" $(lipo -archs "$binary") "
    for arch in $APP_ARCHS; do
        [[ "$archs" == *" $arch "* ]] || die "The archived binary has no $arch code (found:$archs)"
    done
}

# Rilis memakai kode yang sedang di-checkout, jadi tunjukkan apa yang dibangun.
show_source() {
    local branch dirty=""
    branch="$(git rev-parse --abbrev-ref HEAD 2>/dev/null)" || return 0
    [[ -z "$(git status --porcelain --untracked-files=no 2>/dev/null)" ]] || dirty=1
    info "Source: $branch at $(git rev-parse --short HEAD 2>/dev/null)"
    [[ -z "$dirty" ]] || warn "There are uncommitted changes; they will be part of this build"
}

do_archive() {
    local version="$1" build="$2"
    info "Archiving Tabular $version ($build) -> $ARCHIVE_PATH"
    prepare_rust
    run mkdir -p "$OUT_DIR"
    run rm -rf "$ARCHIVE_PATH"

    local settings=() auth=()
    while IFS= read -r s; do settings+=("$s"); done < <(xcode_settings "$version" "$build")
    while IFS= read -r s; do auth+=("$s"); done < <(xcode_auth_args)

    # Nomor dicatat sebelum archive: bila upload gagal di tengah, nomor ini tidak
    # dipakai ulang (lompat satu nomor tidak masalah, nomor ganda ditolak Apple).
    if [[ $DRY_RUN -eq 0 ]]; then
        mkdir -p "$(dirname "$BUILD_NUMBER_FILE")"
        echo "$build" > "$BUILD_NUMBER_FILE"
    fi

    run xcodebuild archive -project "$XCODE_PROJECT" -scheme "$SCHEME" -configuration "$CONFIGURATION" \
        -destination "$APP_DESTINATION" -archivePath "$ARCHIVE_PATH" \
        -allowProvisioningUpdates ${auth[@]+"${auth[@]}"} "${settings[@]}"

    if [[ $DRY_RUN -eq 0 ]]; then
        sanitize_bundle "$ARCHIVE_PATH"
        local plist="$ARCHIVE_PATH/Info.plist" got_version got_build
        got_version="$(/usr/libexec/PlistBuddy -c 'Print :ApplicationProperties:CFBundleShortVersionString' "$plist")"
        got_build="$(/usr/libexec/PlistBuddy -c 'Print :ApplicationProperties:CFBundleVersion' "$plist")"
        [[ "$got_version" == "$version" && "$got_build" == "$build" ]] \
            || die "Archive holds $got_version ($got_build), expected $version ($build)"
        check_architectures
    fi
    ok "Archive ready: $version ($build)"
}

write_export_options() {
    # Xcode 15.3 mengganti nama metode `app-store` menjadi `app-store-connect`.
    local method="app-store-connect" xcode_major
    xcode_major="$(xcodebuild -version 2>/dev/null | awk 'NR == 1 { split($2, v, "."); print v[1] }')"
    if [[ "$xcode_major" =~ ^[0-9]+$ ]] && (( xcode_major < 16 )); then method="app-store"; fi
    cat > "$EXPORT_PLIST" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>method</key>
    <string>$method</string>
    <key>destination</key>
    <string>export</string>
    <key>teamID</key>
    <string>$TEAM_ID</string>
    <key>signingStyle</key>
    <string>automatic</string>
    <key>uploadSymbols</key>
    <true/>
    <key>manageAppVersionAndBuildNumber</key>
    <false/>
</dict>
</plist>
EOF
}

do_export() {
    [[ $DRY_RUN -eq 1 || -d "$ARCHIVE_PATH" ]] || die "No archive at $ARCHIVE_PATH. Run: ./$APP_SCRIPT archive"
    info "Exporting .$APP_PACKAGE_EXT -> $EXPORT_DIR"
    run rm -rf "$EXPORT_DIR"
    run mkdir -p "$EXPORT_DIR"
    [[ $DRY_RUN -eq 1 ]] || write_export_options

    local auth=()
    while IFS= read -r s; do auth+=("$s"); done < <(xcode_auth_args)
    run xcodebuild -exportArchive -archivePath "$ARCHIVE_PATH" -exportOptionsPlist "$EXPORT_PLIST" \
        -exportPath "$EXPORT_DIR" -allowProvisioningUpdates ${auth[@]+"${auth[@]}"}

    if [[ $DRY_RUN -eq 0 ]]; then
        find "$EXPORT_DIR" -maxdepth 1 -name "*.$APP_PACKAGE_EXT" | grep -q . || die "Export finished without a .$APP_PACKAGE_EXT in $EXPORT_DIR"
    fi
    ok "Export done"
}

do_upload() {
    local package=""
    if [[ $DRY_RUN -eq 0 ]]; then
        package="$(find "$EXPORT_DIR" -maxdepth 1 -name "*.$APP_PACKAGE_EXT" 2>/dev/null | head -n 1)"
        [[ -n "$package" ]] || die "No .$APP_PACKAGE_EXT in $EXPORT_DIR. Run: ./$APP_SCRIPT export"
    else
        package="$EXPORT_DIR/Tabular.$APP_PACKAGE_EXT"
    fi

    info "Uploading $(basename "$package") to App Store Connect"
    case "$(auth_mode)" in
        api-key)
            # altool mencari AuthKey_<id>.p8 di API_PRIVATE_KEYS_DIR. Bila file di
            # .env bernama lain, salin ke folder sementara dengan izin 600.
            local keys_dir key_copy=""
            keys_dir="$(dirname "$ASC_KEY_PATH")"
            if [[ "$(basename "$ASC_KEY_PATH")" != "AuthKey_${ASC_KEY_ID}.p8" ]]; then
                keys_dir="$(mktemp -d)"
                key_copy="$keys_dir/AuthKey_${ASC_KEY_ID}.p8"
                # shellcheck disable=SC2064
                trap "rm -rf '$keys_dir'" EXIT
                if [[ $DRY_RUN -eq 0 ]]; then
                    install -m 600 "$ASC_KEY_PATH" "$key_copy"
                fi
            fi
            API_PRIVATE_KEYS_DIR="$keys_dir" run xcrun altool --upload-app -f "$package" -t "$APP_ALTOOL_TYPE" \
                --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
            ;;
        apple-id)
            # `@env:` membuat altool membaca password dari environment, bukan dari
            # argumen proses (yang terlihat di `ps`).
            run xcrun altool --upload-app -f "$package" -t "$APP_ALTOOL_TYPE" -u "$APPLE_ID" -p "@env:APPLE_PASSWORD"
            ;;
        none)
            [[ $DRY_RUN -eq 0 ]] || { warn "No upload credentials in .env"; return 0; }
            die "No upload credentials in .env (ASC_KEY_ID/ASC_ISSUER_ID/ASC_KEY_PATH or APPLE_ID/APPLE_PASSWORD)"
            ;;
    esac
    [[ $DRY_RUN -eq 0 ]] || return 0
    ok "Upload accepted. The build appears in TestFlight after Apple finishes processing (usually 5-30 minutes)."
}

apply_marketing_bump() { # mencetak versi yang dipakai
    local current next
    current="$(read_marketing_version)"
    next="$(bumped_version "$current" "$BUMP")"
    if [[ "$next" != "$current" ]]; then
        info "Version $current -> $next" >&2
        if [[ $DRY_RUN -eq 0 ]]; then
            echo "$next" > VERSION
            ./scripts/sync-version.sh "$next" >&2
        fi
    fi
    echo "$next"
}

# --- Main -------------------------------------------------------------------------
usage() { # komentar pembuka skrip pemanggil
    awk 'NR == 1 { next } !/^#/ { exit } { sub(/^# ?/, ""); print }' "$ROOT_DIR/$APP_SCRIPT"
}

appstore_main() {
    COMMAND="release"
    BUMP="$(setting VERSION_BUMP none)"
    FORCED_BUILD_NUMBER=""
    SKIP_UPLOAD=0
    CLEAN=0
    DRY_RUN=0

    while [[ $# -gt 0 ]]; do
        case "$1" in
            release|archive|export|upload|build|doctor|next-version) COMMAND="$1"; shift ;;
            publish)          COMMAND="upload"; shift ;;
            --bump)           BUMP="${2:-}"; shift 2 ;;
            --build-number)   FORCED_BUILD_NUMBER="${2:-}"; shift 2 ;;
            --skip-upload)    SKIP_UPLOAD=1; shift ;;
            --clean)          CLEAN=1; shift ;;
            --dry-run)        DRY_RUN=1; shift ;;
            -h|--help)        usage; exit 0 ;;
            *)                die "Unknown argument: $1 (see --help)" ;;
        esac
    done

    case "$BUMP" in none|patch|minor|major) ;; *) die "--bump must be none, patch, minor or major" ;; esac
    if [[ -n "$FORCED_BUILD_NUMBER" && ! "$FORCED_BUILD_NUMBER" =~ ^[0-9]+$ ]]; then
        die "--build-number must be a positive integer"
    fi

    case "$COMMAND" in
        doctor)
            doctor || exit 1
            ok "Ready"
            ;;
        next-version)
            echo "$(bumped_version "$(read_marketing_version)" "$BUMP") ($(next_build_number))"
            ;;
        build)
            do_build_check "$(read_marketing_version)" "$(project_build_number)"
            ;;
        archive|release)
            [[ $DRY_RUN -eq 1 ]] || require_ready
            show_source
            if [[ $CLEAN -eq 1 ]]; then run rm -rf "$ARCHIVE_PATH" "$EXPORT_DIR"; fi
            VERSION_NOW="$(apply_marketing_bump)"
            BUILD_NOW="$(next_build_number)"
            info "Tabular for $APP_LABEL: version $VERSION_NOW, build $BUILD_NOW"
            do_archive "$VERSION_NOW" "$BUILD_NOW"
            if [[ "$COMMAND" == "release" ]]; then
                do_export
                if [[ $SKIP_UPLOAD -eq 1 ]]; then
                    ok "Skipped upload (--skip-upload). Package is in $EXPORT_DIR"
                else
                    do_upload
                fi
                ok "Done: Tabular $VERSION_NOW ($BUILD_NOW)"
                if [[ $DRY_RUN -eq 0 ]]; then
                    echo "  Commit the version files: git add VERSION $BUILD_NUMBER_FILE && git commit -m \"$APP_COMMIT_SCOPE: $VERSION_NOW ($BUILD_NOW)\""
                fi
            fi
            ;;
        export)
            [[ $DRY_RUN -eq 1 ]] || require_ready
            do_export
            ;;
        upload)
            [[ $DRY_RUN -eq 1 ]] || require_ready
            do_upload
            ;;
    esac
}
