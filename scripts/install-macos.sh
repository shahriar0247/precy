#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release
app="$HOME/Applications/Precy.app"
mkdir -p "$app/Contents/MacOS"
install -m 755 target/release/precy "$app/Contents/MacOS/precy"
cp scripts/Info.plist "$app/Contents/Info.plist"
codesign --force --sign - "$app"
printf '%s\n' "$app"
