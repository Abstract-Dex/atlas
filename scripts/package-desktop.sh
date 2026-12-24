#!/usr/bin/env bash
# Build the local-only Linux distribution from the repository root.
set -euo pipefail
output=${1:?Pass the destination .tar.gz path}
scripts/check-desktop.sh
cargo build --locked -p atlas-desktop
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
bundle="$stage/atlas"
mkdir "$bundle"
install -m755 "${CARGO_TARGET_DIR:-target}/debug/atlas-desktop" "$bundle/"
strip --strip-debug "$bundle/atlas-desktop"
install -m644 scripts/export-legacy.sql "$bundle/"
(
    cd "$bundle"
    sha256sum atlas-desktop export-legacy.sql > SHA256SUMS
)
tar -czf "$output" -C "$stage" atlas
