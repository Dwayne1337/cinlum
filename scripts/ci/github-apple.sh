#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
# Xcode and the Swift binding and home-loading checks all link this tree.
export CARGO_TARGET_DIR="$PWD/target"

platform="${1:?Use iOS or tvOS}"
mode="${2:?Use simulator or device}"
family="${3:-device}"
case "$platform:$mode" in
  iOS:simulator) rust_target=aarch64-apple-ios-sim; sdk=iphonesimulator ;;
  iOS:device) rust_target=aarch64-apple-ios; sdk=iphoneos ;;
  tvOS:simulator) rust_target=aarch64-apple-tvos-sim; sdk=appletvsimulator ;;
  tvOS:device) rust_target=aarch64-apple-tvos; sdk=appletvos ;;
  *) echo "Unsupported Apple build: $platform $mode" >&2; exit 2 ;;
esac
[[ "$(uname -m)" == arm64 ]] || { echo "Apple CI requires an ARM64 Mac" >&2; exit 2; }
# Keep Cargo and rustc on the same rustup toolchain even on Macs with Homebrew Rust.
rust_bin_dir="$(dirname "$(rustup which rustc)")"
export PATH="$rust_bin_dir:$PATH"
out="$PWD/target/apple-ci/$platform-$family"
# Keep Xcode's incremental state outside the Cargo cache cleanup boundary too.
build_root="${RUNNER_TEMP:-$PWD/.local/ci-tools}/cinlum-apple-build"
derived_data="${CINLUM_APPLE_DERIVED_DATA:-$build_root/DerivedData-$platform-$family}"
mkdir -p "$out" "$build_root"
{
  xcodebuild -version
  xcrun --sdk "$sdk" --show-sdk-version
  rustc --version
  git rev-parse HEAD
} > "$out/toolchain.txt"

# Only the second family in this job can reuse the exact same SDK and target.
reuse_ios=false
if [[ "$platform:$mode:$family" == iOS:simulator:iPad && "${CINLUM_REUSE_IOS_SIM:-}" == true ]]; then
  reuse_ios=true
else
  xcodegen_bin="$(bash scripts/ci/github-xcodegen.sh)"

  rustup target add "$rust_target"
  cargo build --locked -p cinlum-core --release
  mkdir -p apps/apple/Shared/Generated
  cargo run --locked -p uniffi-bindgen -- generate \
    --library target/release/libcinlum_core.dylib --language swift \
    --out-dir apps/apple/Shared/Generated
  if [[ "$platform:$mode:$family" == iOS:simulator:iPhone ]]; then
    bash scripts/check-home-loading.sh
  fi
fi

# Clang rejects multiple Apple deployment-target variables in one environment.
unset MACOSX_DEPLOYMENT_TARGET IPHONEOS_DEPLOYMENT_TARGET TVOS_DEPLOYMENT_TARGET
if [[ "$platform" == iOS ]]; then
  export IPHONEOS_DEPLOYMENT_TARGET=17.0
else
  export TVOS_DEPLOYMENT_TARGET=17.0
fi
if [[ "$reuse_ios" != true ]]; then
  cargo rustc --locked --lib --crate-type staticlib -p cinlum-core --release --target "$rust_target"
  (cd apps/apple && "$xcodegen_bin" generate --spec project.yml)
  if [[ "$platform:$mode:$family" == iOS:simulator:iPhone && -n "${GITHUB_OUTPUT:-}" ]]; then
    echo "ios_sim_ready=true" >> "$GITHUB_OUTPUT"
  fi
fi

args=(
  -project apps/apple/Cinlum.xcodeproj -scheme "Cinlum-$platform"
  -configuration Release -sdk "$sdk" -derivedDataPath "$derived_data"
  -clonedSourcePackagesDirPath "$build_root/SourcePackages"
  CODE_SIGNING_ALLOWED=NO ONLY_ACTIVE_ARCH=YES
)
if [[ "$mode" == simulator ]]; then
  simulator="$(python3 scripts/ci/github-simulator.py "$platform" "$family")"
  cleanup() {
    xcrun simctl shutdown "$simulator" >/dev/null 2>&1 || true
    xcrun simctl delete "$simulator" >/dev/null 2>&1 || true
  }
  trap cleanup EXIT
  xcrun simctl boot "$simulator"
  xcrun simctl bootstatus "$simulator" -b
  result_bundle="$out/TestResults-$(date -u +%Y%m%dT%H%M%SZ)-$$.xcresult"
  xcodebuild "${args[@]}" \
    -destination "platform=$platform Simulator,id=$simulator" \
    -destination-timeout 120 -parallel-testing-enabled NO \
    -resultBundlePath "$result_bundle" test 2>&1 | tee "$out/xcodebuild.log"
  xcrun xcresulttool get test-results summary --path "$result_bundle" > "$out/test-summary.json"
  python3 scripts/ci/github-test-results.py xctest "$out/test-summary.json"
else
  xcodebuild "${args[@]}" -destination "generic/platform=$platform" build 2>&1 | tee "$out/xcodebuild.log"
fi
