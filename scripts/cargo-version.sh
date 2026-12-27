#!/usr/bin/env bash
# Cetak versi Tabular dari Cargo.toml root.
#
# Urutan: `[workspace.package] version` (bila workspace mewariskan versi ke
# crate anggota lewat `version.workspace = true`), lalu `[package] version`.
# `version.workspace = true` dan `version` di tabel dependensi diabaikan.
#
# Usage: scripts/cargo-version.sh [path/to/Cargo.toml]
set -euo pipefail

MANIFEST="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/Cargo.toml}"

awk '
/^[ \t]*\[/ {
    sec = $0
    sub(/[ \t]*#.*$/, "", sec)
    gsub(/[ \t]/, "", sec)
    next
}
/^[ \t]*version[ \t]*=[ \t]*"/ {
    v = $0
    sub(/^[^"]*"/, "", v)
    sub(/".*$/, "", v)
    if (sec == "[workspace.package]" && ws == "") ws = v
    else if (sec == "[package]" && pkg == "") pkg = v
}
END {
    if (ws != "") print ws
    else if (pkg != "") print pkg
    else exit 1
}
' "$MANIFEST"
