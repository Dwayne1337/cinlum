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
fi

if [[ "$mode" == simulator ]]; then
  cleanup() {
    [[ -n "${simulator:-}" ]] || return 0
    xcrun simctl shutdown "$simulator" >/dev/null 2>&1 || true
    xcrun simctl delete "$simulator" >/dev/null 2>&1 || true
  }
  boot() {
    local id
    id="$(python3 scripts/ci/github-simulator.py "$platform" "$1")"
    printf '%s\n' "$id" > "$2"
    xcrun simctl boot "$id"
  }
  start_simulator() {
    simulator="$(python3 scripts/ci/github-simulator.py "$platform" "$family")"
    xcrun simctl boot "$simulator"
    destination=(-destination "platform=$platform Simulator,id=$simulator" -destination-timeout 120)
  }
  simulator=""
  parallel_pid=""
  boot_pid=""
  boot_dir="$(mktemp -d "$build_root/boot.XXXXXX")"
  finish() {
    local result=$? parallel_result=0
    if [[ -n "$boot_pid" ]]; then wait "$boot_pid" || true; fi
    if [[ -z "$simulator" && -s "$boot_dir/primary" ]]; then simulator="$(cat "$boot_dir/primary")"; fi
    cleanup
    if [[ -s "$boot_dir/ipad" && -z "$parallel_pid" ]]; then
      simulator="$(cat "$boot_dir/ipad")"
      cleanup
    fi
    if [[ -n "$parallel_pid" ]]; then
      wait "$parallel_pid" || parallel_result=$?
      if [[ "$result" == 0 ]]; then result=$parallel_result; fi
    fi
    rm -rf "$boot_dir"
    exit "$result"
  }
  trap finish EXIT
  # Start CoreSimulator while Cargo is busy. The child takes ownership of
  # the second simulator only once the shared test products are ready.
  if [[ "$reuse_ios" == true && -n "${CINLUM_BOOTED_IPAD:-}" ]]; then
    simulator="$CINLUM_BOOTED_IPAD"
  else
    (
      boot "$family" "$boot_dir/primary"
      if [[ "$family" == iPhone && "${CINLUM_PARALLEL_IPAD:-}" == true && -n "${GITHUB_OUTPUT:-}" ]]; then
        boot iPad "$boot_dir/ipad"
      fi
    ) &
    boot_pid=$!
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
  xcodegen_bin="$(bash scripts/ci/github-xcodegen.sh)"
  rustup target add "$rust_target"
  cargo rustc --locked --lib --crate-type staticlib -p cinlum-core --release --target "$rust_target"
  # UniFFI reads metadata directly from the target archive. Only the
  # optimized macOS home-loading executable needs a host library.
  mkdir -p apps/apple/Shared/Generated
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
    parallel_pid=$!
  fi
  (cd apps/apple && "$xcodegen_bin" generate --spec project.yml)
fi

args=(
  -project apps/apple/Cinlum.xcodeproj -scheme "Cinlum-$platform"
  -configuration Release -sdk "$sdk" -derivedDataPath "$derived_data"
  -clonedSourcePackagesDirPath "$build_root/SourcePackages"
  CODE_SIGNING_ALLOWED=NO ONLY_ACTIVE_ARCH=YES
  "CINLUM_CODEC_CACHE=$build_root/codecs"
)
if [[ "$mode" == simulator ]]; then
  if [[ -n "$boot_pid" ]]; then
    wait "$boot_pid"
    boot_pid=""
    simulator="$(cat "$boot_dir/primary")"
  fi
  destination=(-destination "platform=$platform Simulator,id=$simulator" -destination-timeout 120)
  test_args=("${args[@]}")
  action=test
  if [[ "$platform" == iOS ]]; then
    if [[ "$reuse_ios" != true ]]; then
      xcodebuild "${args[@]}" "${destination[@]}" build-for-testing 2>&1 | tee "$out/build.log"
    fi
    # Use the produced test specification directly. This avoids resolving
    # packages, rerunning build phases or thinning assets for a new family.
    shopt -s nullglob
    specs=("$derived_data"/Build/Products/*.xctestrun)
    [[ ${#specs[@]} == 1 ]] || { echo "Expected exactly one iOS test specification" >&2; exit 1; }
    test_args=(-xctestrun "${specs[0]}")
    action=test-without-building
    if [[ "$family" == iPhone && -n "${GITHUB_OUTPUT:-}" ]]; then
      echo "ios_sim_ready=true" >> "$GITHUB_OUTPUT"
      # Both processes read the completed test products. Each owns its own
      # simulator, timeout retry, logs and result bundles.
      if [[ "${CINLUM_PARALLEL_IPAD:-}" == true ]]; then
        CINLUM_BOOTED_IPAD="$(cat "$boot_dir/ipad")" CINLUM_REUSE_IOS_SIM=true \
          CINLUM_APPLE_DERIVED_DATA="$derived_data" \
          bash scripts/ci/github-apple.sh iOS simulator iPad &
        parallel_pid=$!
        echo "ipad_started=true" >> "$GITHUB_OUTPUT"
      fi
    fi
  fi
  for attempt in 1 2; do
    xcrun simctl bootstatus "$simulator" -b
    attempt_out="$out/attempt-$attempt"
    mkdir -p "$attempt_out"
    result_bundle="$attempt_out/TestResults-$(date -u +%Y%m%dT%H%M%SZ)-$$.xcresult"
    summary="$attempt_out/test-summary.json"
    status=0
    xcodebuild "${test_args[@]}" "${destination[@]}" -parallel-testing-enabled NO \
      -resultBundlePath "$result_bundle" "$action" 2>&1 | tee "$attempt_out/xcodebuild.log" || status=$?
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
