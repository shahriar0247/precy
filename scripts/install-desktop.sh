#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release
npm ci --prefix desktop
npm run build --prefix desktop
cargo build --locked --release --manifest-path desktop/src-tauri/Cargo.toml
case "$(uname -s)" in
  Linux)
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    mkdir -p "$HOME/.local/bin" "$data/applications" "$data/icons/hicolor/scalable/apps"
    install -m 755 target/release/precy "$HOME/.local/bin/precy-engine.new"
    mv "$HOME/.local/bin/precy-engine.new" "$HOME/.local/bin/precy-engine"
    install -m 755 desktop/src-tauri/target/release/precy-desktop "$HOME/.local/bin/precy-desktop.new"
    mv "$HOME/.local/bin/precy-desktop.new" "$HOME/.local/bin/precy-desktop"
    install -m 644 assets/precy.svg "$data/icons/hicolor/scalable/apps/app.precy.kvm.svg"
    sed "s|@EXEC@|$HOME/.local/bin/precy-desktop|" scripts/app.precy.kvm.desktop > "$data/applications/app.precy.kvm.desktop"
    ;;
  Darwin)
    sh scripts/install-macos.sh
    app="$HOME/Applications/Precy.app"
    install -m 755 target/release/precy "$app/Contents/MacOS/precy-engine.new"
    mv "$app/Contents/MacOS/precy-engine.new" "$app/Contents/MacOS/precy-engine"
    install -m 755 desktop/src-tauri/target/release/precy-desktop "$app/Contents/MacOS/precy.new"
    mv "$app/Contents/MacOS/precy.new" "$app/Contents/MacOS/precy"
    codesign --force --deep --sign - "$app"
    ;;
  *) printf '%s\n' "Use the Windows release build for this platform." >&2; exit 1 ;;
esac
