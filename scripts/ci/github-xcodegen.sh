#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

print_executable() {
  case "$1" in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s/%s\n' "$PWD" "$1" ;;
  esac
}

xcodegen_bin="$(command -v xcodegen || true)"
if [[ -n "$xcodegen_bin" ]] && [[ "$("$xcodegen_bin" --version)" == 'Version: 2.49.0' ]]; then
  print_executable "$xcodegen_bin"
  exit 0
fi

# rust-cache deliberately prunes non-Cargo files below target/. Keep the Swift
# package outside that tree so a restored Rust cache cannot truncate this tool.
revision=45ad520d50c26f42b0f4e823e8dd5e18e3ae27c9
tool="${RUNNER_TEMP:-$PWD/.local/ci-tools}/cinlum-xcodegen-$revision"
mkdir -p "$tool"
if [[ ! -f "$tool/.git/HEAD" ]]; then
  git -C "$tool" init --quiet
fi
if ! git -C "$tool" cat-file -e "$revision^{commit}" 2>/dev/null; then
  git -C "$tool" fetch --quiet --depth 1 https://github.com/yonaskolb/XcodeGen.git "$revision"
fi
# Restore tracked source files even after an interrupted or incomplete checkout.
git -C "$tool" checkout --quiet --force --detach "$revision"
[[ "$(git -C "$tool" rev-parse HEAD)" == "$revision" ]]
[[ -f "$tool/Package.swift" ]] || { echo 'XcodeGen Package.swift is missing' >&2; exit 1; }
swift build --package-path "$tool" --configuration release --product xcodegen >&2
xcodegen_bin="$tool/.build/release/xcodegen"
[[ "$("$xcodegen_bin" --version)" == 'Version: 2.49.0' ]]
print_executable "$xcodegen_bin"
