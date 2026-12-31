#!/usr/bin/env bash
# Builds the Rust core (crate lp-ffi) as a shared library for the Kotlin apps, places it where
# Gradle expects it and generates the UniFFI Kotlin bindings (library mode, package
# com.localpocket.core.ffi). Design: docs/architecture-android-windows.md D9.
#
#   scripts/build-core-kotlin.sh [debug|release] [--if-needed] [--targets "t1 t2 ..."]
#
#   --targets    space-separated Rust targets (default: all four below). The host target
#                aarch64-apple-darwin is always built (bindings are generated from it). On Linux
#                (CI) x86_64-unknown-linux-gnu takes its place.
#   --if-needed  do nothing when every requested library and the bindings exist and are newer
#                than every core source.
#
# Outputs (all gitignored):
#   kotlin/core/build/generated/uniffi/com/localpocket/core/ffi/lp_ffi.kt   bindings
#   kotlin/android/src/main/jniLibs/{arm64-v8a,x86_64}/liblp_ffi.so          Android
#   kotlin/core/build/generated/jna/darwin-aarch64/liblp_ffi.dylib          Mac (JVM tests, desktop app)
#   kotlin/core/build/generated/jna/linux-x86-64/liblp_ffi.so               Linux (JVM tests in CI)
#   kotlin/core/build/generated/jna/win32-x86-64/lp_ffi.dll                 Windows desktop app
#
# Targets and linkers:
#   aarch64-linux-android, x86_64-linux-android   Android NDK (ANDROID_NDK_HOME, default
#                                                 ~/Library/Android/sdk/ndk/28.2.13676358), API 26
#   x86_64-pc-windows-gnu                         mingw-w64 (brew install mingw-w64)
#   aarch64-apple-darwin                          host toolchain
set -euo pipefail

PROFILE=debug
IF_NEEDED=0
ALL_TARGETS="aarch64-apple-darwin aarch64-linux-android x86_64-linux-android x86_64-pc-windows-gnu"
TARGETS_ARG="$ALL_TARGETS"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --if-needed) IF_NEEDED=1 ;;
    --targets) shift; TARGETS_ARG="$1" ;;
    --targets=*) TARGETS_ARG="${1#--targets=}" ;;
    debug|release) PROFILE="$1" ;;
    *) echo "usage: $0 [debug|release] [--if-needed] [--targets \"...\"]" >&2; exit 2 ;;
  esac
  shift
done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
KT="$ROOT/kotlin"
GEN="$KT/core/build/generated"
BINDINGS_DIR="$GEN/uniffi"
BINDINGS="$BINDINGS_DIR/com/localpocket/core/ffi/lp_ffi.kt"
JNA_DIR="$GEN/jna"
JNI_DIR="$KT/android/src/main/jniLibs"

read -r -a TARGETS <<< "$TARGETS_ARG"
HOST=aarch64-apple-darwin
if [[ "$(uname -s)" == Linux ]]; then
  HOST=x86_64-unknown-linux-gnu
  TARGETS=("${TARGETS[@]/#aarch64-apple-darwin/$HOST}")   # Gradle asks for the Mac's by name
fi
[[ " ${TARGETS[*]} " == *" $HOST "* ]] || TARGETS=("$HOST" "${TARGETS[@]}")

case "$PROFILE" in
  debug) PROFILE_FLAG=""; PROFILE_DIR=debug ;;
  release) PROFILE_FLAG="--release"; PROFILE_DIR=release ;;
esac

out_of() {
  case "$1" in
    aarch64-apple-darwin) echo "$JNA_DIR/darwin-aarch64/liblp_ffi.dylib" ;;
    x86_64-unknown-linux-gnu) echo "$JNA_DIR/linux-x86-64/liblp_ffi.so" ;;
    x86_64-pc-windows-gnu) echo "$JNA_DIR/win32-x86-64/lp_ffi.dll" ;;
    aarch64-linux-android) echo "$JNI_DIR/arm64-v8a/liblp_ffi.so" ;;
    x86_64-linux-android) echo "$JNI_DIR/x86_64/liblp_ffi.so" ;;
    *) echo "unsupported target $1" >&2; exit 2 ;;
  esac
}
built_of() {
  case "$1" in
    *-apple-darwin) echo "liblp_ffi.dylib" ;;
    *-windows-gnu) echo "lp_ffi.dll" ;;
    *) echo "liblp_ffi.so" ;;
  esac
}

if [[ $IF_NEEDED == 1 ]]; then
  ok=1
  [[ -f "$BINDINGS" ]] || ok=0
  for t in "${TARGETS[@]}"; do [[ -f "$(out_of "$t")" ]] || ok=0; done
  if [[ $ok == 1 ]]; then
    newer="$(find "$ROOT/core/crates" "$ROOT/core/Cargo.toml" "$ROOT/core/Cargo.lock" -newer "$BINDINGS" \
      \( -name '*.rs' -o -name '*.toml' -o -name 'Cargo.lock' \) -not -path '*/target/*' -not -path '*/tests/*' -print -quit 2>/dev/null)"
    if [[ -z "$newer" ]]; then
      echo "==> build-core-kotlin: up to date"
      exit 0
    fi
  fi
fi

# shellcheck source=env.sh
source "$ROOT/scripts/env.sh"
export CARGO_TARGET_DIR="${LP_FFI_TARGET_DIR:-$ROOT/core/target/kotlin}"
export MACOSX_DEPLOYMENT_TARGET=14.0

# Android NDK and mingw-w64 linkers and C compilers.
# shellcheck source=env-kotlin.sh
source "$ROOT/scripts/env-kotlin.sh"

echo "==> build-core-kotlin ($PROFILE) targets: ${TARGETS[*]}"
cd "$ROOT/core"
if [[ $PROFILE == release ]]; then
  # Panic messages name source files: keep this Mac's user name out of what is published.
  export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=/build --remap-path-prefix=$ROOT=/faveshare"
fi
TARGET_FLAGS=()
for t in "${TARGETS[@]}"; do TARGET_FLAGS+=(--target "$t"); done
# shellcheck disable=SC2086
cargo build -p lp-ffi --lib $PROFILE_FLAG "${TARGET_FLAGS[@]}"

for t in "${TARGETS[@]}"; do
  src="$CARGO_TARGET_DIR/$t/$PROFILE_DIR/$(built_of "$t")"
  dst="$(out_of "$t")"
  mkdir -p "$(dirname "$dst")"
  if ! cmp -s "$src" "$dst"; then cp "$src" "$dst"; fi
  printf '    %-26s %s\n' "$t" "$(du -h "$dst" | cut -f1)"
done

# Kotlin bindings from the host library (library mode reads uniffi.toml through cargo metadata).
STAGE="$CARGO_TARGET_DIR/kotlin-gen"
rm -rf "$STAGE" && mkdir -p "$STAGE"
cargo run -q -p lp-ffi --features bindgen --bin uniffi-bindgen -- \
  generate --library "$(out_of "$HOST")" --language kotlin --out-dir "$STAGE" --no-format
gen="$(find "$STAGE" -name '*.kt' | head -1)"
mkdir -p "$(dirname "$BINDINGS")"
if ! cmp -s "$gen" "$BINDINGS"; then cp "$gen" "$BINDINGS"; echo "  updated bindings"; fi
touch "$BINDINGS"
echo "==> $BINDINGS"
