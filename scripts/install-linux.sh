#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release
data="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$HOME/.local/bin" "$data/applications" "$data/icons/hicolor/scalable/apps"
install -m 755 target/release/precy "$HOME/.local/bin/precy.new"
mv "$HOME/.local/bin/precy.new" "$HOME/.local/bin/precy"
install -m 644 assets/precy.svg "$data/icons/hicolor/scalable/apps/app.precy.kvm.svg"
sed "s|@EXEC@|$HOME/.local/bin/precy|" scripts/app.precy.kvm.desktop > "$data/applications/app.precy.kvm.desktop"
