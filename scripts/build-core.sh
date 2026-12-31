#!/usr/bin/env bash
# Builds the Rust core (crate lp-ffi) for Apple platforms, generates the Swift bindings with
# UniFFI (library mode) and assembles apple/Packages/LocalPocketCoreFFI/LocalPocketCoreFFI.xcframework.
#
#   scripts/build-core.sh [debug|release|auto] [--if-needed]
#
#   auto         the profile of the last build (release when there is none)
#   --if-needed  do nothing (in well under a second) when the XCFramework and the generated Swift
#                file exist and are newer than every core source (crates/**, Cargo.toml, Cargo.lock).
#                Used by the Xcode scheme pre-actions and by `xcodegen generate` (preGenCommand), so
#                the apps build from a clean checkout and pick up core changes.
#
# Environment overrides:
#   LP_FFI_TARGET_DIR   cargo target dir (default core/target/ffi)
#   LP_TARGETS          space-separated Rust targets (default: macOS arm64, iOS device, iOS simulator arm64)
#
# Adding Intel slices: add x86_64-apple-darwin and/or x86_64-apple-ios to LP_TARGETS (and
# `rustup target add` them). The script merges archs of the same platform with `lipo` because an
# XCFramework holds one library per platform variant.
#
# Idempotent: re-running only rebuilds what changed; the generated Swift file is rewritten only
# when its content changes, so SwiftPM/Xcode do not recompile it needlessly.
set -euo pipefail

PROFILE=debug
IF_NEEDED=0
for arg in "$@"; do
  case "$arg" in
    --if-needed) IF_NEEDED=1 ;;
    *) PROFILE="$arg" ;;
  esac
done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PKG="$ROOT/apple/Packages/LocalPocketCoreFFI"
SWIFT_OUT="$PKG/Sources/LocalPocketCoreFFI"
XCF="$PKG/LocalPocketCoreFFI.xcframework"
PROFILE_MARK="$PKG/.build-core-profile"   # last profile built (not checked in)

if [[ "$PROFILE" == auto ]]; then
  PROFILE="$(cat "$PROFILE_MARK" 2>/dev/null || echo release)"
fi

if [[ $IF_NEEDED == 1 ]]; then
  if [[ -f "$XCF/Info.plist" && -f "$SWIFT_OUT/LocalPocketCoreFFI.swift" ]]; then
    newer="$(find "$ROOT/core/crates" "$ROOT/core/Cargo.toml" "$ROOT/core/Cargo.lock" -newer "$XCF/Info.plist" \
      \( -name '*.rs' -o -name '*.toml' -o -name 'Cargo.lock' -o -name '*.proto' \) -not -path '*/target/*' -not -path '*/tests/*' -not -path '*/benches/*' -print -quit 2>/dev/null)"
    if [[ -z "$newer" ]]; then
      echo "==> build-core: up to date ($XCF)"
      exit 0
    fi
    echo "==> build-core: $newer changed since the last build"
  else
    echo "==> build-core: no XCFramework yet"
  fi
  # Called from Xcode (scheme pre-action): drop the app's build settings so cargo/cc build every
  # target with its own SDK.
  unset SDKROOT ARCHS PLATFORM_NAME EFFECTIVE_PLATFORM_NAME TOOLCHAINS LD CC CXX CPLUSPLUS LDPLUSPLUS LIBTOOL \
        LLVM_TARGET_TRIPLE_SUFFIX DEPLOYMENT_TARGET_SETTING_NAME CLANG_MODULES_BUILD_SESSION_FILE 2>/dev/null || true
fi

case "$PROFILE" in
  debug) PROFILE_FLAG=""; PROFILE_DIR=debug ;;
  release) PROFILE_FLAG="--release"; PROFILE_DIR=release ;;
  *) echo "usage: $0 [debug|release|auto] [--if-needed]" >&2; exit 2 ;;
esac

# shellcheck source=env.sh
source "$ROOT/scripts/env.sh"

export CARGO_TARGET_DIR="${LP_FFI_TARGET_DIR:-$ROOT/core/target/ffi}"
export IPHONEOS_DEPLOYMENT_TARGET=17.0
export MACOSX_DEPLOYMENT_TARGET=14.0
read -r -a TARGETS <<< "${LP_TARGETS:-aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim}"

STAGE="$CARGO_TARGET_DIR/apple-staging/$PROFILE_DIR"
LIB=liblp_ffi.a
FFI_MODULE=LocalPocketCoreRust   # must match ffi_module_name in core/crates/lp-ffi/uniffi.toml
SWIFT_MODULE=LocalPocketCoreFFI  # must match module_name in core/crates/lp-ffi/uniffi.toml

now() { perl -MTime::HiRes=time -e 'printf "%.2f", time'; }
T_START=$(now)
T_LAST=$T_START
step() {
  local t; t=$(now)
  printf '  %-34s %6.1f s\n' "$1" "$(echo "$t - $T_LAST" | bc)"
  T_LAST=$t
}

echo "==> build-core ($PROFILE) targets: ${TARGETS[*]}"
cd "$ROOT/core"

# 1. Static libraries for every target in one cargo invocation (shares the dependency graph).
if [[ $PROFILE == release ]]; then
  # Panic messages name source files: keep this Mac's user name out of what is published.
  export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=/build --remap-path-prefix=$ROOT=/faveshare"
fi
TARGET_FLAGS=()
for t in "${TARGETS[@]}"; do TARGET_FLAGS+=(--target "$t"); done
# shellcheck disable=SC2086  # PROFILE_FLAG is empty or one word (bash 3.2 has no safe empty arrays)
cargo build -p lp-ffi --lib $PROFILE_FLAG "${TARGET_FLAGS[@]}"
step "cargo build (${#TARGETS[@]} targets)"

# 2. Swift bindings, library mode. The bindgen binary is built for the host (no --target), so its
#    `bindgen` feature never leaks into the libraries above. Metadata comes from a built library.
META_LIB="$CARGO_TARGET_DIR/${TARGETS[0]}/$PROFILE_DIR/$LIB"
rm -rf "$STAGE/gen" && mkdir -p "$STAGE/gen"
cargo run -q -p lp-ffi --features bindgen --bin uniffi-bindgen -- \
  generate --library "$META_LIB" --language swift --out-dir "$STAGE/gen" --no-format
step "uniffi-bindgen (swift)"

# 3. Swift source into the package (only if changed); header + modulemap into the staging dir.
mkdir -p "$SWIFT_OUT"
if ! cmp -s "$STAGE/gen/$SWIFT_MODULE.swift" "$SWIFT_OUT/$SWIFT_MODULE.swift"; then
  cp "$STAGE/gen/$SWIFT_MODULE.swift" "$SWIFT_OUT/$SWIFT_MODULE.swift"
  echo "  updated Sources/$SWIFT_MODULE/$SWIFT_MODULE.swift"
fi
# Headers go in a subdirectory named after the module: Xcode merges the Headers of all
# XCFrameworks into one include dir, and a top-level module.modulemap would collide.
HDRS="$STAGE/headers"
rm -rf "$HDRS" && mkdir -p "$HDRS/$FFI_MODULE"
cp "$STAGE/gen/$FFI_MODULE.h" "$HDRS/$FFI_MODULE/"
cp "$STAGE/gen/$FFI_MODULE.modulemap" "$HDRS/$FFI_MODULE/module.modulemap"

# 4. One library per platform variant (lipo when several archs share a platform).
platform_of() {
  case "$1" in
    *-apple-darwin) echo macos ;;
    *-apple-ios-sim|x86_64-apple-ios) echo ios-sim ;;
    *-apple-ios) echo ios ;;
    *) echo "unsupported target $1" >&2; exit 2 ;;
  esac
}
XCF_ARGS=()
for p in macos ios ios-sim; do
  libs=()
  for t in "${TARGETS[@]}"; do
    [[ "$(platform_of "$t")" == "$p" ]] && libs+=("$CARGO_TARGET_DIR/$t/$PROFILE_DIR/$LIB")
  done
  [[ ${#libs[@]} -eq 0 ]] && continue
  if [[ ${#libs[@]} -eq 1 ]]; then
    out="${libs[0]}"
  else
    mkdir -p "$STAGE/$p" && out="$STAGE/$p/$LIB"
    lipo -create "${libs[@]}" -output "$out"
  fi
  XCF_ARGS+=(-library "$out" -headers "$HDRS")
done

rm -rf "$XCF"
xcodebuild -create-xcframework "${XCF_ARGS[@]}" -output "$XCF" > /dev/null
step "xcframework"
echo "$PROFILE" > "$PROFILE_MARK"

printf '  %-34s %6.1f s\n' "total" "$(echo "$(now) - $T_START" | bc)"
echo "==> $XCF ($(du -sh "$XCF" | cut -f1))"
for d in "$XCF"/*/; do
  [[ -f "$d$LIB" ]] && printf '    %-28s %s\n' "$(basename "$d")" "$(du -h "$d$LIB" | cut -f1)"
done
