#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# Update AUR packaging metadata and push it to the external AUR repository.
# Usage:
#   scripts/update-aur.sh [all|tabular|tabular-bin]
#
# Environment variables:
#   TARGET_REPO        Override destination repo directory (or parent directory for 'all')
#   AUR_REPO_URL       Override AUR remote git URL (for single package)
#   PKGVER             Override pkgver (defaults to version from Cargo.toml)
#   PKGREL             Override pkgrel (default: 1)
#   GIT_AUTHOR_NAME    Override git author name (default: Tabular CI or existing)
#   GIT_AUTHOR_EMAIL   Override git author email (default: support@tabular.id or existing)
# ==============================================================================

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_PKG="${1:-all}"

# Extract version from Cargo.toml using Python's tomllib with fallback to grep/sed
get_cargo_version() {
  local ver=""
  if command -v python3 >/dev/null 2>&1; then
    ver="$(python3 - <<'PY' 2>/dev/null || true
import pathlib, sys
try:
    import tomllib
except ModuleNotFoundError:
    try:
        import tomli as tomllib
    except ModuleNotFoundError:
        sys.exit(1)
cargo_toml = pathlib.Path("Cargo.toml")
if cargo_toml.exists():
    data = tomllib.loads(cargo_toml.read_text())
    # Workspace: versi di [workspace.package]; [package] berisi
    # `version.workspace = true` (tabel, bukan string).
    ver = data.get("workspace", {}).get("package", {}).get("version")
    if not isinstance(ver, str):
        ver = data.get("package", {}).get("version", "")
    print(ver if isinstance(ver, str) else "")
PY
)"
  fi
  if [[ -z "${ver}" ]]; then
    ver="$(bash "${ROOT_DIR}/scripts/cargo-version.sh" "${ROOT_DIR}/Cargo.toml" || true)"
  fi
  echo "${ver}"
}

CARGO_VERSION="$(get_cargo_version)"
if [[ -z "${CARGO_VERSION}" ]]; then
  echo "Failed to determine version from Cargo.toml" >&2
  exit 1
fi

VERSION="${PKGVER:-${CARGO_VERSION}}"
VERSION="${VERSION#v}" # remove leading 'v' if present
REL="${PKGREL:-1}"

# Helper to run makepkg --printsrcinfo safely (even if running as root in container/CI)
run_makepkg_srcinfo() {
  local dir="$1"
  (
    cd "${dir}"
    if [[ "$(id -u)" -eq 0 ]]; then
      # makepkg prohibits running as root even for --printsrcinfo.
      if ! id -u builder >/dev/null 2>&1; then
        useradd -m builder 2>/dev/null || true
      fi
      chmod -R a+r "${dir}" 2>/dev/null || true
      su builder -c "cd '${dir}' && makepkg --printsrcinfo" > .SRCINFO.tmp
    else
      makepkg --printsrcinfo > .SRCINFO.tmp
    fi
    # Ganti .SRCINFO hanya bila hasilnya tidak kosong; redirect langsung ke
    # .SRCINFO akan mengosongkan file lama walau makepkg gagal.
    if [[ ! -s .SRCINFO.tmp ]]; then
      rm -f .SRCINFO.tmp
      echo "Error: makepkg --printsrcinfo produced no output in ${dir}" >&2
      exit 1
    fi
    mv .SRCINFO.tmp .SRCINFO
  )
}

# sed -i yang portabel (GNU dan BSD/macOS). `sed -i -e` di BSD menganggap "-e"
# sebagai sufiks backup dan meninggalkan file "PKGBUILD-e".
sed_inplace() {
  local expr="$1" file="$2"
  sed -e "${expr}" "${file}" > "${file}.tmp" && mv "${file}.tmp" "${file}"
}

update_single_package() {
  local package="$1"
  local pkgbuild_dir=""
  local default_target_repo=""

  case "${package}" in
    tabular)
      pkgbuild_dir="${ROOT_DIR}"
      default_target_repo="${HOME}/Documents/PROJECT/TABULAR/tabular-aur"
      ;;
    tabular-bin)
      pkgbuild_dir="${ROOT_DIR}/aur/tabular-bin"
      default_target_repo="${HOME}/Documents/PROJECT/TABULAR/tabular-bin-aur"
      ;;
    *)
      echo "Unknown package variant: ${package}" >&2
      echo "Usage: $0 [all|tabular|tabular-bin]" >&2
      exit 1
      ;;
  esac

  echo ""
  echo "============================================================"
  echo " Processing AUR package: ${package}"
  echo "============================================================"

  # Determine target repository directory
  local target_repo=""
  if [[ -n "${TARGET_REPO:-}" ]]; then
    if [[ "${TARGET_PKG}" == "all" ]]; then
      target_repo="${TARGET_REPO}/${package}"
    else
      target_repo="${TARGET_REPO}"
    fi
  elif [[ -d "${default_target_repo}" ]]; then
    target_repo="${default_target_repo}"
  else
    target_repo="${ROOT_DIR}/dist/aur/${package}"
  fi

  local aur_url=""
  if [[ -n "${AUR_REPO_URL:-}" && "${TARGET_PKG}" != "all" ]]; then
    aur_url="${AUR_REPO_URL}"
  else
    aur_url="ssh://aur@aur.archlinux.org/${package}.git"
  fi

  # If target repo is not a git repo, clone it
  if [[ ! -d "${target_repo}/.git" ]]; then
    echo "Cloning ${aur_url} into ${target_repo}..."
    mkdir -p "$(dirname "${target_repo}")"
    if ! git clone "${aur_url}" "${target_repo}"; then
      echo "Warning: Could not clone from ${aur_url}." >&2
    fi
  else
    echo "Syncing latest changes for ${package} in ${target_repo}..."
    (
      cd "${target_repo}"
      git pull --ff-only origin master 2>/dev/null || git pull --ff-only 2>/dev/null || true
    )
  fi

  echo "Updating PKGBUILD (${package}) to version ${VERSION}-${REL}..."
  sed_inplace "s/^pkgver=.*/pkgver=${VERSION}/" "${pkgbuild_dir}/PKGBUILD"
  sed_inplace "s/^pkgrel=.*/pkgrel=${REL}/" "${pkgbuild_dir}/PKGBUILD"

  echo "Regenerating .SRCINFO for ${package}..."
  run_makepkg_srcinfo "${pkgbuild_dir}"

  echo "Copying packaging files to ${target_repo}..."
  mkdir -p "${target_repo}"
  cp "${pkgbuild_dir}/PKGBUILD" "${target_repo}/PKGBUILD"
  cp "${pkgbuild_dir}/.SRCINFO" "${target_repo}/.SRCINFO"

  if [[ -f "${pkgbuild_dir}/tabular-bin.install" ]]; then
    cp "${pkgbuild_dir}/tabular-bin.install" "${target_repo}/tabular-bin.install"
  fi

  if [[ -d "${target_repo}/.git" ]]; then
    echo "Committing and pushing changes for ${package} in ${target_repo}..."
    (
      cd "${target_repo}"
      git config --global --add safe.directory "${target_repo}" 2>/dev/null || true

      if ! git config user.name >/dev/null 2>&1; then
        git config user.name "${GIT_AUTHOR_NAME:-Tabular CI}"
      fi
      if ! git config user.email >/dev/null 2>&1; then
        git config user.email "${GIT_AUTHOR_EMAIL:-support@tabular.id}"
      fi

      FILES_TO_ADD=("PKGBUILD" ".SRCINFO")
      if [[ -f "tabular-bin.install" ]]; then
        FILES_TO_ADD+=("tabular-bin.install")
      fi

      git add "${FILES_TO_ADD[@]}"
      if git diff --cached --quiet; then
        echo "No changes to commit for ${package}."
      else
        git commit -m "${package} ${VERSION}"
        git push origin master || git push
        echo "Successfully committed and pushed ${package} ${VERSION} to AUR."
      fi
    )
  else
    echo "Warning: ${target_repo} is not a git repository. Skipping commit/push."
  fi
}

case "${TARGET_PKG}" in
  all)
    update_single_package "tabular"
    update_single_package "tabular-bin"
    ;;
  tabular|tabular-bin)
    update_single_package "${TARGET_PKG}"
    ;;
  *)
    echo "Unknown package variant: ${TARGET_PKG}" >&2
    echo "Usage: $0 [all|tabular|tabular-bin]" >&2
    exit 1
    ;;
esac

echo ""
echo "AUR packaging update complete."
