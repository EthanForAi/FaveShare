#!/usr/bin/env bash
# Builds the signed Google Play bundle (Android is free: no Play Billing, no BILLING permission):
#   kotlin/android/build/outputs/bundle/release/android-release.aab
# The upload keystore lives outside the repo (default ~/.faveshare-keys/faveshare-upload.jks);
# its password is read from the macOS login Keychain item "faveshare-android-upload" (account
# "upload"). Play App Signing holds the app signing key.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export LP_UPLOAD_STORE_FILE="${LP_UPLOAD_STORE_FILE:-$HOME/.faveshare-keys/faveshare-upload.jks}"
[[ -f "$LP_UPLOAD_STORE_FILE" ]] || { echo "missing keystore $LP_UPLOAD_STORE_FILE" >&2; exit 1; }
LP_UPLOAD_STORE_PASSWORD="$(security find-generic-password -s faveshare-android-upload -a upload -w)"
export LP_UPLOAD_STORE_PASSWORD
export JAVA_HOME="${JAVA_HOME:-/Applications/Android Studio.app/Contents/jbr/Contents/Home}"
"$ROOT/scripts/build-core-kotlin.sh" release --targets "aarch64-apple-darwin aarch64-linux-android x86_64-linux-android"
cd "$ROOT/kotlin"
./gradlew --no-configuration-cache :android:bundleRelease "$@"
AAB="$ROOT/kotlin/android/build/outputs/bundle/release/android-release.aab"
"$JAVA_HOME/bin/jarsigner" -verify "$AAB" >/dev/null && echo "==> signed: $AAB"
