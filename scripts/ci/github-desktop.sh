#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

bash scripts/build-desktop.sh
mkdir -p target/ci-artifacts
case "$(uname -s)" in
  Darwin)
    app=target/release/Cinlum.app
    test -x "$app/Contents/MacOS/Cinlum"
    test -s "$app/Contents/Resources/AppIcon.icns"
    test -s "$app/Contents/Resources/LICENSE"
    test -s "$app/Contents/Resources/CREDITS.md"
    codesign --verify --deep --strict "$app"
    file "$app/Contents/MacOS/Cinlum"
    ditto -c -k --sequesterRsrc --keepParent "$app" "target/ci-artifacts/Cinlum-macOS-$(uname -m)-ci.zip"
    ;;
  Linux)
    test -x target/release/cinlum
    test -s target/release/licenses/velorra/LICENSE
    mkdir -p target/release/shaders
    cp -R assets/shaders/. target/release/shaders/
    # Archive before artifact upload so executable permissions survive download.
    tar -czf "target/ci-artifacts/Cinlum-Linux-$(uname -m)-ci.tar.gz" \
      -C target/release cinlum licenses shaders
    ;;
  *) echo "Unsupported Unix build host" >&2; exit 2 ;;
esac
