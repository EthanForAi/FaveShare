# Cross-compilation environment for the Kotlin targets of the core (Android NDK, mingw-w64).
# Source it before cargo, e.g.:
#   source scripts/env.sh && source scripts/env-kotlin.sh
#   (cd core && cargo check -p lp-ffi --target x86_64-pc-windows-gnu)
# rusqlite builds SQLite from source, so every target needs a C compiler as well as a linker.
NDK="${ANDROID_NDK_HOME:-$HOME/Library/Android/sdk/ndk/28.2.13676358}"
NDK_BIN="$NDK/toolchains/llvm/prebuilt/$(uname -s | tr 'A-Z' 'a-z')-x86_64/bin"
LP_ANDROID_API=26
for t in aarch64-linux-android x86_64-linux-android; do
  up="$(echo "$t" | tr 'a-z-' 'A-Z_')"; low="${t//-/_}"
  export "CARGO_TARGET_${up}_LINKER=$NDK_BIN/${t}${LP_ANDROID_API}-clang"
  export "CC_${low}=$NDK_BIN/${t}${LP_ANDROID_API}-clang"
  export "AR_${low}=$NDK_BIN/llvm-ar"
done
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
