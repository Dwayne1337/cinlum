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
record_toolchain() {
  xcodebuild -version
  xcrun --sdk "$sdk" --show-sdk-version
  rustc --version
  git rev-parse HEAD
} > "$out/toolchain.txt"

if [[ "$mode" == simulator ]]; then
  cleanup() {
    [[ -n "${simulator:-}" ]] || return 0
    xcrun simctl shutdown "$simulator" >/dev/null 2>&1 || true
    xcrun simctl delete "$simulator" >/dev/null 2>&1 || true
  }
  start_simulator() {
    local status boot_attempt
    for boot_attempt in 1 2; do
      simulator="$(python3 scripts/ci/github-simulator.py "$platform" "$family")"
      if xcrun simctl boot "$simulator"; then
        destination=(-destination "platform=$platform Simulator,id=$simulator" -destination-timeout 120)
        return 0
      else
        status=$?
      fi
      # Darwin ETIMEDOUT: launchd_sim can fail to bind a new session.
      if [[ "$status" != 60 || "$boot_attempt" != 1 ]]; then
        return "$status"
      fi
      echo "::warning::Boot timed out on $family. Retrying once on a fresh simulator."
      cleanup
      simulator=""
    done
  }
  simulator=""
  worker_pid=""
  wait_for_worker() {
    local status=0
    [[ -n "$worker_pid" ]] || return 0
    wait "$worker_pid" || status=$?
    worker_pid=""
    return "$status"
  }
  finish() {
    local result=$? worker_result=0
    cleanup
    wait_for_worker || worker_result=$?
    if [[ "$result" == 0 ]]; then result=$worker_result; fi
    exit "$result"
  }
  trap finish EXIT
fi

if [[ "$platform:$mode" == iOS:simulator && "${CINLUM_IOS_TEST_ONLY:-}" == true ]]; then
  # Creating a fresh device is independent of the downloaded products.
  # Never give Xcode the test specification until its identity is verified.
  (
    record_toolchain
    bash scripts/ci/github-ios-products.sh unpack "$derived_data/Build" "$out/toolchain.txt"
  ) &
  worker_pid=$!
  start_simulator
  wait_for_worker
else
  record_toolchain
  # Clang rejects multiple Apple deployment-target variables in one environment.
  unset MACOSX_DEPLOYMENT_TARGET IPHONEOS_DEPLOYMENT_TARGET TVOS_DEPLOYMENT_TARGET
  if [[ "$platform" == iOS ]]; then
    export IPHONEOS_DEPLOYMENT_TARGET=17.0
  else
    export TVOS_DEPLOYMENT_TARGET=17.0
  fi
  xcodegen_bin="$(bash scripts/ci/github-xcodegen.sh)"
  mkdir -p apps/apple/Shared/Generated
  args=(
    -project apps/apple/Cinlum.xcodeproj -scheme "Cinlum-$platform"
    -configuration Release -sdk "$sdk" -derivedDataPath "$derived_data"
    -clonedSourcePackagesDirPath "$build_root/SourcePackages"
    CODE_SIGNING_ALLOWED=NO ONLY_ACTIVE_ARCH=YES
    "CINLUM_CODEC_CACHE=$build_root/codecs"
  )
  if [[ "$platform:$mode" == iOS:simulator ]]; then
    # Resolve MPVKit and prepare the host generator during the target build.
    # The ci and release profiles have separate output locks. Limit the
    # generator to one job so the simulator library keeps most of the CPU.
    (cd apps/apple && "$xcodegen_bin" generate --spec project.yml)
    (
      xcodebuild "${args[@]}" -resolvePackageDependencies 2>&1 | tee "$out/packages.log"
      cargo build --locked --profile ci -p uniffi-bindgen --jobs 1
    ) &
    worker_pid=$!
  fi
  rustup target add "$rust_target"
  cargo rustc --locked --lib --crate-type staticlib -p cinlum-core --release --target "$rust_target"
  if [[ "$platform:$mode" == iOS:simulator ]]; then
    wait_for_worker
    args+=(-skipPackageUpdates COMPILER_INDEX_STORE_ENABLE=NO)
  fi
  # UniFFI reads metadata directly from the target archive. Only the
  # optimized macOS home-loading executable needs a host library.
  cargo run --locked --profile ci -p uniffi-bindgen -- generate \
    --library "target/$rust_target/release/libcinlum_core.a" --language swift \
    --out-dir apps/apple/Shared/Generated
  if [[ "$platform:$mode" == tvOS:simulator ]]; then
    # The host executable and Xcode read the same generated Swift sources
    # but write to different build trees. finish waits for both checks.
    (
      unset TVOS_DEPLOYMENT_TARGET
      cargo build --locked -p cinlum-core --release
      bash scripts/check-home-loading.sh
    ) &
    worker_pid=$!
  fi
  (cd apps/apple && "$xcodegen_bin" generate --spec project.yml)

  if [[ "$platform:$mode" == iOS:simulator ]]; then
    xcodebuild "${args[@]}" -destination "generic/platform=iOS Simulator" \
      ARCHS=arm64 build-for-testing 2>&1 | tee "$out/build.log"
    if [[ "$family" == build ]]; then
      bash scripts/ci/github-ios-products.sh pack "$derived_data/Build" "$out/toolchain.txt"
      exit 0
    fi
  fi
fi

if [[ "$mode" == simulator ]]; then
  if [[ -z "$simulator" ]]; then start_simulator; fi
  if [[ "$platform" == iOS ]]; then
    # A launch retry reuses this family's exact test products.
    shopt -s nullglob
    specs=("$derived_data"/Build/Products/*.xctestrun)
    [[ ${#specs[@]} == 1 ]] || { echo "Expected exactly one iOS test specification" >&2; exit 1; }
    test_args=(-xctestrun "${specs[0]}")
    action=test-without-building
  else
    test_args=("${args[@]}")
    action=test
  fi
  for attempt in 1 2; do
    if [[ "$platform" == iOS ]]; then
      # Xcode can initialize its test session while CoreSimulator finishes
      # booting the destination. Require both processes to succeed.
      xcrun simctl bootstatus "$simulator" -b &
      worker_pid=$!
    else
      # tvOS already has a concurrent macOS host check.
      xcrun simctl bootstatus "$simulator" -b
    fi
    attempt_out="$out/attempt-$attempt"
    mkdir -p "$attempt_out"
    result_bundle="$attempt_out/TestResults-$(date -u +%Y%m%dT%H%M%SZ)-$$.xcresult"
    summary="$attempt_out/test-summary.json"
    status=0
    xcodebuild "${test_args[@]}" "${destination[@]}" -parallel-testing-enabled NO \
      -resultBundlePath "$result_bundle" "$action" 2>&1 | tee "$attempt_out/xcodebuild.log" || status=$?
    if [[ "$platform" == iOS ]]; then wait_for_worker; fi
    xcrun xcresulttool get test-results summary --path "$result_bundle" > "$summary"
    if [[ "$status" == 0 ]]; then
      python3 scripts/ci/github-test-results.py xctest "$summary"
      break
    fi
    if [[ "$platform" != iOS || "$attempt" != 1 || "$status" != 65 ]] ||
        ! python3 scripts/ci/github-test-results.py ios-launch-timeout "$summary"; then
      exit "$status"
    fi
    echo "::warning::Xcode timed out launching Cinlum on $family. Retrying once on a fresh simulator."
    cleanup
    start_simulator
  done
else
  xcodebuild "${args[@]}" -destination "generic/platform=$platform" build 2>&1 | tee "$out/xcodebuild.log"
fi
