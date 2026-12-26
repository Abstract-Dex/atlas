#!/usr/bin/env bash
set -euo pipefail

output=${1:?Pass the destination .zip path}
if [[ $(uname -s) != Darwin || $(uname -m) != arm64 ]]; then
    echo 'Run on an Apple Silicon Mac with a native arm64 shell.' >&2
    exit 1
fi

scripts/check-desktop.sh
cargo build --locked -p atlas-desktop
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/Atlas.app"
mkdir -p "$app/Contents/MacOS"
binary="$app/Contents/MacOS/atlas-desktop"
install -m755 "${CARGO_TARGET_DIR:-target}/debug/atlas-desktop" "$binary"
lipo "$binary" -verify_arch arm64
strip -S "$binary"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>com.abstract-dex.atlas</string>
    <key>CFBundleName</key><string>Atlas</string>
    <key>CFBundleExecutable</key><string>atlas-desktop</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ditto -c -k --keepParent "$app" "$output"
shasum -a 256 "$output"
