#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
# Xcode and the Swift binding and home-loading checks all link this tree.
export CARGO_TARGET_DIR="$PWD/target"
# Build the dylib and run bindgen on the host. The app build passes --target.
unset CARGO_BUILD_TARGET

TARGET="${1:-simulator}" # simulator | device
[[ "$TARGET" == simulator || "$TARGET" == device ]] || {
    echo "Usage: $0 [simulator|device]" >&2; exit 2;
}

if [[ "$TARGET" == "device" ]]; then
    RUST_TARGET="aarch64-apple-tvos"
    SDK="appletvos"
    DEST="generic/platform=tvOS"
else
    RUST_TARGET="aarch64-apple-tvos-sim"
    SDK="appletvsimulator"
    DEST="generic/platform=tvOS Simulator"
fi

echo "==> Generating Swift UniFFI bindings..."
cargo build -p cinlum-core --release --locked
mkdir -p apps/apple/Shared/Generated
cargo run --locked -p uniffi-bindgen -- generate \
    --library target/release/libcinlum_core.dylib \
    --language swift \
    --out-dir apps/apple/Shared/Generated

echo "==> Generating Apple monorepo Xcode project..."
(cd apps/apple && xcodegen generate --spec project.yml)

echo "==> Building Rust core for ${RUST_TARGET}..."
if TVOS_DEPLOYMENT_TARGET=17.0 cargo rustc --lib --crate-type staticlib -p cinlum-core --release --locked --target "$RUST_TARGET"; then
    echo "==> Building Cinlum-tvOS (${SDK})..."
    xcodebuild \
        -project apps/apple/Cinlum.xcodeproj \
        -scheme Cinlum-tvOS \
        -configuration Release \
        -sdk "$SDK" \
        -destination "$DEST" \
        CODE_SIGNING_ALLOWED=NO \
        build
    echo "==> tvOS (${TARGET}) build succeeded!"
else
    echo "ERROR: Rust build for '${RUST_TARGET}' failed; see compiler output above."
    echo "If the target is missing, run: rustup target add aarch64-apple-tvos aarch64-apple-tvos-sim"
    exit 1
fi
