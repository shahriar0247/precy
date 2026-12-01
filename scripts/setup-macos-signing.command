#!/bin/sh
cd "$(dirname "$0")" || exit 1
umask 077
folder="$HOME/Library/Application Support/PrecyBuild"
mkdir -p "$folder"
sh ./setup-macos-signing.sh > "$folder/setup.log" 2>&1
result=$?
cat "$folder/setup.log"
printf '\nSetup exit status: %s\n' "$result"
exit "$result"
