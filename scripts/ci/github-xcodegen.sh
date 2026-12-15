#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# XcodeGen 2.49.0 (45ad520d50c26f42b0f4e823e8dd5e18e3ae27c9).
# Verify the published archive before extracting any executable or preset.
sha256=ae5598b33a19ad1e23e775d6648f97375c3529c970905f489358a21055b65e53
tool="${RUNNER_TEMP:-$PWD/.local/ci-tools}/cinlum-xcodegen"
mkdir -p "$tool"
cd "$tool"
archive="xcodegen-$sha256.zip"
if [[ ! -f "$archive" ]]; then
  curl --fail --location --silent --show-error --retry 3 \
    https://github.com/yonaskolb/XcodeGen/releases/download/2.49.0/xcodegen.zip \
    -o "$archive"
fi
printf '%s  %s\n' "$sha256" "$archive" | shasum -a 256 -c - >&2
unzip -qo "$archive"
xcodegen_bin="$PWD/xcodegen/bin/xcodegen"
[[ "$("$xcodegen_bin" --version)" == 'Version: 2.49.0' ]]
printf '%s\n' "$xcodegen_bin"
