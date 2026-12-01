#!/bin/sh
cd "$(dirname "$0")/.." || exit 1
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
umask 077
folder="$HOME/Library/Application Support/PrecyBuild"
mkdir -p "$folder"
sh scripts/install-desktop.sh > "$folder/install.log" 2>&1
result=$?
tail -40 "$folder/install.log"
printf '\nInstallation exit status: %s\n' "$result"
if test "$result" -eq 0; then open "$HOME/Applications/Precy.app"; fi
exit "$result"
