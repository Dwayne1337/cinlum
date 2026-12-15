#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
# CI passes the version resolved by the quality job. Standalone runs use
# the same checkout pin unless the caller explicitly selected a toolchain.
if [[ -z "${RUSTUP_TOOLCHAIN:-}" ]]; then
  RUSTUP_TOOLCHAIN="$(python3 -I - <<'PY'
import re, tomllib
with open("rust-toolchain.toml", "rb") as source:
    channel = tomllib.load(source)["toolchain"]["channel"]
if not isinstance(channel, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", channel):
    raise SystemExit("rust-toolchain.toml must pin an exact Rust version")
print(channel)
PY
)"
fi
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal \
  --target aarch64-linux-android --target x86_64-linux-android

# Hosted runners install the SDK without always adding sdkmanager to PATH.
export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/usr/local/lib/android/sdk}}"
sdkmanager_bin="$(command -v sdkmanager || true)"
if [[ -z "$sdkmanager_bin" ]]; then
  sdkmanager_bin="$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager"
fi
[[ -x "$sdkmanager_bin" ]] || { echo "Android sdkmanager is missing under $ANDROID_HOME" >&2; exit 1; }
# Large NDK downloads occasionally arrive truncated on hosted runners.
# sdkmanager skips installed packages and verifies each download on retry.
install_sdk_packages() {
  local attempt status
  for attempt in 1 2 3; do
    "$sdkmanager_bin" "$@" && return 0
    status=$?
    if (( attempt == 3 )); then
      return "$status"
    fi
    echo "Android SDK installation failed (attempt $attempt/3), retrying..." >&2
    sleep "$((attempt * 10))"
  done
}
install_sdk_packages --sdk_root="$ANDROID_HOME" \
  "platforms;android-37.0" "build-tools;36.0.0" "ndk;28.2.13676358"

if [[ -n "${GITHUB_ENV:-}" ]]; then
  printf 'ANDROID_HOME=%s\nANDROID_SDK_ROOT=%s\nANDROID_NDK_HOME=%s/ndk/28.2.13676358\n' \
    "$ANDROID_HOME" "$ANDROID_HOME" "$ANDROID_HOME" >> "$GITHUB_ENV"
fi
if [[ -n "${GITHUB_PATH:-}" ]]; then
  printf '%s\n' "$(dirname "$sdkmanager_bin")" "$ANDROID_HOME/platform-tools" "$ANDROID_HOME/emulator" >> "$GITHUB_PATH"
fi
