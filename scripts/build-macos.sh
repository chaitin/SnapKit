#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo '需要在 macOS 上构建' >&2; exit 1; }
out="${CARGO_TARGET_DIR:-target}/release"
if [ "${SNAPKIT_UNIVERSAL:-0}" = 1 ]; then
    root="${CARGO_TARGET_DIR:-target}"
    sh scripts/cargo-macos.sh --universal build --locked --release --features standalone --bins
    out="$root/universal/release"
    mkdir -p "$out"
    for bin in snapkit snapkit-agent; do
        lipo -create "$root/aarch64-apple-darwin/release/$bin" "$root/x86_64-apple-darwin/release/$bin" -output "$out/$bin"
    done
else
    sh scripts/cargo-macos.sh build --locked --release --features standalone --bins
fi
app="$out/SnapKit.app"
identity="${1:--}"
mkdir -p "$app/Contents/MacOS"
install -m 644 macos/Info.plist "$app/Contents/Info.plist"
install -m 755 "$out/snapkit" "$app/Contents/MacOS/snapkit"
install -m 755 "$out/snapkit-agent" "$app/Contents/MacOS/SnapKitAgent"
plutil -lint "$app/Contents/Info.plist"
codesign --force --options runtime --sign "$identity" "$app/Contents/MacOS/snapkit"
codesign --force --options runtime --sign "$identity" "$app"
codesign --verify --strict --deep "$app"
printf '已构建 %s\n' "$app"
