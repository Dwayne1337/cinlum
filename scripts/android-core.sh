#!/usr/bin/env bash
# Called by Gradle. Both abis share the same UniFFI Kotlin interface.
set -euo pipefail
cd "$(dirname "$0")/.."
out=$1
ndk="$2/ndk/$3"
case "$(uname -s)" in
    Darwin) host=darwin-x86_64 ;;
    Linux) host=linux-x86_64 ;;
    *) echo "Use a macOS or Linux Android build host." >&2; exit 1 ;;
esac
bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
if [[ ! -x "$bin/llvm-ar" ]]; then
    echo "Install NDK $3 in $2 using the Android SDK Manager." >&2
    exit 1
fi

# Resolve rustup's active toolchain, including the repository pin or an explicit
# RUSTUP_TOOLCHAIN override. Never silently substitute the moving stable channel.
cinlum_rust_sysroot="$("$(rustup which rustc)" --print sysroot)"
export PATH="$cinlum_rust_sysroot/bin:$PATH"
if [[ "$host" == darwin-* ]]; then
    export DYLD_FALLBACK_LIBRARY_PATH="$cinlum_rust_sysroot/lib:${DYLD_FALLBACK_LIBRARY_PATH:-}"
fi
export ANDROID_NDK_HOME="$ndk"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
IFS=, read -ra abis <<< "$4"
for abi in "${abis[@]}"; do
    case "$abi" in
        arm64-v8a) target=aarch64-linux-android ;;
        x86_64) target=x86_64-linux-android ;;
        *) echo "Unsupported ABI $abi" >&2; exit 1 ;;
    esac
    key=${target//-/_}
    upper=$(echo "$key" | tr '[:lower:]' '[:upper:]')
    export "CC_$key=$bin/${target}26-clang" "CXX_$key=$bin/${target}26-clang++"
    export "AR_$key=$bin/llvm-ar" "CARGO_TARGET_${upper}_LINKER=$bin/${target}26-clang"
    cargo build --locked --release --target "$target" -p cinlum-core
    library="$CARGO_TARGET_DIR/$target/release/libcinlum_core.so"
    mkdir -p "$out/jniLibs/$abi"
    "$bin/llvm-strip" --strip-debug -o "$out/jniLibs/$abi/libcinlum_core.so" "$library"
done
cargo run --locked -p uniffi-bindgen -- generate --library "$library" --no-format --language kotlin --out-dir "$out/kotlin"
