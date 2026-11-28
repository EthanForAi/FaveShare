#!/usr/bin/env bash
# Builds the signed Google Play bundle (Play Billing on, LP_UNLOCKED false):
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
# Play reviewer code (Keychain item "faveshare-play-review-code", account "review") and its last
# day (lpReviewUntil in ~/.gradle/gradle.properties, or LP_REVIEW_UNTIL). Either missing = off.
REVIEW_ARGS=()
if REVIEW_CODE="$(security find-generic-password -s faveshare-play-review-code -a review -w 2>/dev/null)"; then
  REVIEW_ARGS+=("-PlpReviewCode=$REVIEW_CODE")
else
  echo "warning: no review code in the Keychain; the review code field is off" >&2
fi
[[ -n "${LP_REVIEW_UNTIL:-}" ]] && REVIEW_ARGS+=("-PlpReviewUntil=$LP_REVIEW_UNTIL")
grep -qs '^lpReviewUntil=' "$HOME/.gradle/gradle.properties" || [[ -n "${LP_REVIEW_UNTIL:-}" ]] \
  || echo "warning: lpReviewUntil not set; the review code field is off" >&2
export JAVA_HOME="${JAVA_HOME:-/Applications/Android Studio.app/Contents/jbr/Contents/Home}"
"$ROOT/scripts/build-core-kotlin.sh" release --targets "aarch64-apple-darwin aarch64-linux-android x86_64-linux-android"
cd "$ROOT/kotlin"
./gradlew --no-configuration-cache :android:bundleRelease ${REVIEW_ARGS[@]+"${REVIEW_ARGS[@]}"} "$@"
AAB="$ROOT/kotlin/android/build/outputs/bundle/release/android-release.aab"
"$JAVA_HOME/bin/jarsigner" -verify "$AAB" >/dev/null && echo "==> signed: $AAB"
