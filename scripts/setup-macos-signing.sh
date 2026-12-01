#!/bin/sh
# Local development identity: key stays in the user's login keychain.
# No Apple account, password argument, downloaded certificate or repo secret.
set -eu
test "$(uname -s)" = Darwin || { echo "Run this on macOS." >&2; exit 1; }
name="Precy Local Development"
identity=$(security find-identity -v -p codesigning | awk -v name="$name" 'index($0,"\"" name "\""){print $2;exit}')
if test -z "$identity"; then
    umask 077
    temporary=$(mktemp -d)
    trap 'rm -rf "$temporary"' EXIT HUP INT TERM
    keychain="$HOME/Library/Keychains/login.keychain-db"
    existing=$(security find-identity -p codesigning | awk -v name="$name" 'index($0,"\"" name "\""){print $2;exit}')
    if test -n "$existing"; then
        security find-certificate -c "$name" -p "$keychain" > "$temporary/certificate.pem"
    else
      openssl req -new -x509 -newkey rsa:3072 -nodes -days 3650 \
        -subj "/CN=$name/" \
        -addext "basicConstraints=critical,CA:FALSE" \
        -addext "keyUsage=critical,digitalSignature" \
        -addext "extendedKeyUsage=codeSigning" \
        -keyout "$temporary/key.pem" -out "$temporary/certificate.pem" >/dev/null 2>&1
      security import "$temporary/key.pem" -k "$keychain" -T /usr/bin/codesign
      security import "$temporary/certificate.pem" -k "$keychain"
    fi
    # User-domain trust, restricted to code signing. macOS may request local
    # authorization. Never change TLS, system trust or other app identities.
    security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$temporary/certificate.pem"
    identity=$(security find-identity -v -p codesigning | awk -v name="$name" 'index($0,"\"" name "\""){print $2;exit}')
fi
test -n "$identity" || { echo "No valid local signing identity. Complete macOS authorization and retry." >&2; exit 1; }
folder="$HOME/Library/Application Support/PrecyBuild"
mkdir -p "$folder"
umask 077
printf '%s\n' "$identity" > "$folder/signing-identity"
printf '%s\n' "Saved the local signing identity. Future desktop installs reuse it. Re-grant Precy permissions once after the first signed install."
