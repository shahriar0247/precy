#!/bin/sh
set -eu
app=${1:?Expected application bundle path}
identity=${PRECY_SIGN_IDENTITY:-}
saved="$HOME/Library/Application Support/PrecyBuild/signing-identity"
if test -z "$identity" && test -f "$saved"; then
    identity=$(cat "$saved")
fi
if test -z "$identity"; then
    printf '%s\n' "Using ad-hoc signing: macOS may require permissions again after updates. For stable local builds, run scripts/setup-macos-signing.sh once." >&2
    identity=-
fi
if test -f "$app/Contents/MacOS/precy-engine"; then
    codesign --force --sign "$identity" "$app/Contents/MacOS/precy-engine"
fi
codesign --force --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
