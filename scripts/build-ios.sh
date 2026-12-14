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
    RUST_TARGET="aarch64-apple-ios"
    SDK="iphoneos"
    DEST="generic/platform=iOS"
else
    RUST_TARGET="aarch64-apple-ios-sim"
    SDK="iphonesimulator"
    DEST="generic/platform=iOS Simulator"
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
# Only the static library is linked into the app. Use its deployment target
# for native dependencies too (including the arm64 stack probes in aws-lc).
if IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo rustc --lib --crate-type staticlib -p cinlum-core --release --locked --target "$RUST_TARGET"; then
    echo "==> Building Cinlum-iOS (${SDK})..."
    xcodebuild \
        -project apps/apple/Cinlum.xcodeproj \
        -scheme Cinlum-iOS \
        -configuration Release \
        -sdk "$SDK" \
        -destination "$DEST" \
        CODE_SIGNING_ALLOWED=NO \
        build
    echo "==> iOS (${TARGET}) build succeeded!"
else
    echo "ERROR: Rust build for '${RUST_TARGET}' failed; see compiler output above."
    echo "If the target is missing, run: rustup target add aarch64-apple-ios aarch64-apple-ios-sim"
    exit 1
fi
