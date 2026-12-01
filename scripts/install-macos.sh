#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release
app="$HOME/Applications/Precy.app"
icons=$(mktemp -d)
trap 'rm -r "$icons/Precy.iconset"; rmdir "$icons"' EXIT
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons/Precy.iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/precy.png --out "$icons/Precy.iconset/icon_${size}x${size}.png" >/dev/null
    pixels=$((size * 2))
    sips -z "$pixels" "$pixels" assets/precy.png --out "$icons/Precy.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons/Precy.iconset" -o "$app/Contents/Resources/Precy.icns"
install -m 755 "${PRECY_DESKTOP_BINARY:-target/release/precy}" "$app/Contents/MacOS/precy.new"
mv "$app/Contents/MacOS/precy.new" "$app/Contents/MacOS/precy"
install -m 755 target/release/precy "$app/Contents/MacOS/precy-engine.new"
mv "$app/Contents/MacOS/precy-engine.new" "$app/Contents/MacOS/precy-engine"
cp scripts/Info.plist "$app/Contents/Info.plist"
mkdir -p "$app/Contents/Resources/Signing"
install -m 755 scripts/setup-macos-signing.sh scripts/setup-macos-signing.command "$app/Contents/Resources/Signing/"
sh scripts/sign-macos.sh "$app"
printf '%s\n' "$app"
