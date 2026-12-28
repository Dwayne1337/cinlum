#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
unset CARGO_BUILD_TARGET

if [[ "$(uname -s)" == "Darwin" ]] && ! command -v xcodegen >/dev/null; then
    echo "ERROR: Install XcodeGen with 'brew install xcodegen' (see docs/BUILDING.md)." >&2
    exit 1
fi

echo "==> Running Rust workspace tests (cinlum-core + cinlum-desktop)..."
cargo test --workspace --locked

echo "==> Building Cinlum Desktop (Rust + native GPUI)..."
./scripts/build-desktop.sh

if [[ "$(uname -s)" == "Darwin" ]]; then
    # Xcode and the Swift binding and home-loading checks all link this tree.
    export CARGO_TARGET_DIR="$PWD/target"
    echo "==> Building cinlum-core release + generating Swift UniFFI bindings for iOS & tvOS..."
    cargo build --locked -p cinlum-core --release
    mkdir -p apps/apple/Shared/Generated
    cargo run --locked -p uniffi-bindgen -- generate \
        --library target/release/libcinlum_core.dylib \
        --language swift \
        --out-dir apps/apple/Shared/Generated

    echo "==> Regenerating Apple Xcode project (Cinlum-iOS & Cinlum-tvOS)..."
    (cd apps/apple && xcodegen generate --spec project.yml)

    echo "==> Verifying optimized Swift AppState home loading and sidebar persistence..."
    ./scripts/check-home-loading.sh

    echo "==> Typechecking all iOS Swift sources against iOS Simulator SDK..."
    IOS_SDK="$(xcrun --sdk iphonesimulator --show-sdk-path)"
    SWIFT_PACKAGES="${CINLUM_SWIFT_PACKAGES:-$ROOT_DIR/target/apple-packages}"
    xcodebuild -resolvePackageDependencies -project apps/apple/Cinlum.xcodeproj \
        -scheme Cinlum-iOS -clonedSourcePackagesDirPath "$SWIFT_PACKAGES"
    MPV_FRAMEWORKS="$SWIFT_PACKAGES/artifacts/mpvkit/Libmpv/Libmpv.xcframework/ios-arm64_x86_64-simulator"
    IOS_FILES=()
    while IFS= read -r f; do
        IOS_FILES+=("$f")
    done < <(find apps/apple/Shared apps/apple/iOS -name '*.swift' | sort)

    swiftc \
        -typecheck \
        -target arm64-apple-ios17.0-simulator \
        -sdk "$IOS_SDK" -F "$MPV_FRAMEWORKS" \
        -import-objc-header apps/apple/Shared/Generated/cinlum_coreFFI.h \
        -I apps/apple/Shared/Generated \
        "${IOS_FILES[@]}"

    echo "==> Typechecking all tvOS Swift sources against tvOS Simulator SDK..."
    TVOS_SDK="$(xcrun --sdk appletvsimulator --show-sdk-path)"
    TVOS_FILES=()
    while IFS= read -r f; do
        TVOS_FILES+=("$f")
    done < <(find apps/apple/Shared apps/apple/tvOS -name '*.swift' | sort)

    swiftc \
        -typecheck \
        -target arm64-apple-tvos17.0-simulator \
        -sdk "$TVOS_SDK" \
        -import-objc-header apps/apple/Shared/Generated/cinlum_coreFFI.h \
        -I apps/apple/Shared/Generated \
        "${TVOS_FILES[@]}"
    echo "==> iOS/tvOS Swift checks passed!"
else
    echo "==> iOS/tvOS Swift checks skipped (requires macOS)."
fi

echo "==> Rust workspace tests and GPUI desktop build passed!"
