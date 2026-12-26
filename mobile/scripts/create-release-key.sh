#!/usr/bin/env bash
# Creates the key that signs all public versions of the Android app. The owner of the project runs
# this once. Usage: create-release-key.sh DIRECTORY, a private directory outside the repository.
set -euo pipefail
umask 077

fail() { echo "Error: $*" >&2; exit 1; }

[[ $# -eq 1 ]] || fail "Name one private directory outside the repository."
command -v keytool >/dev/null || fail "keytool was not found. Install a JDK, version 17 or newer."

repository="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
directory="$(realpath -m -- "$1")"
case "$directory/" in
  "$repository"/*) fail "The key must not be inside the repository." ;;
esac
mkdir -p "$directory"

store="$directory/onyx-transfer-release.p12"
properties="$directory/keystore.properties"
for file in "$store" "$properties"; do
  [[ ! -e "$file" ]] || fail "$file exists already. A key is never replaced."
done

# The password never appears on the screen or in the arguments of a process.
ONYX_KEY_PASSWORD="$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')"
export ONYX_KEY_PASSWORD
[[ ${#ONYX_KEY_PASSWORD} -eq 64 ]] || fail "No random password could be created."

keytool -genkeypair -storetype PKCS12 -keystore "$store" -alias onyx-transfer \
  -keyalg RSA -keysize 4096 -sigalg SHA256withRSA -validity 18250 \
  -dname "CN=ONYX Transfer" -storepass:env ONYX_KEY_PASSWORD -keypass:env ONYX_KEY_PASSWORD

# The path of the key is relative to this file, so both can be moved together.
printf 'storeFile=%s\nstorePassword=%s\nkeyAlias=onyx-transfer\nkeyPassword=%s\n' \
  "$(basename "$store")" "$ONYX_KEY_PASSWORD" "$ONYX_KEY_PASSWORD" > "$properties"

echo "Created the release key in $directory"
keytool -list -v -keystore "$store" -storepass:env ONYX_KEY_PASSWORD | grep -E 'SHA256:' | sed 's/^[[:space:]]*/Certificate /'
unset ONYX_KEY_PASSWORD
echo "Copy the whole directory to an offline medium or a password manager now."
echo "Without these two files, no update of the app can ever be published."
