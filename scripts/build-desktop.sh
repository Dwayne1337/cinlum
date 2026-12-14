#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source "$ROOT_DIR/scripts/lib/build-support.sh"

# Match the bundle's advertised minimum on every local and hosted macOS build.
if [[ "$(uname -s)" == "Darwin" ]]; then
    export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
fi

# Source release archives carry their identity stamp. Explicit CI variables keep
# priority; packaging compares them with the stamp before publishing a binary.
if [[ -f "$ROOT_DIR/release-version.json" ]]; then
    python3 "$ROOT_DIR/scripts/version.py" check
    CINLUM_STAMP_IDENTITY="$(python3 - "$ROOT_DIR/release-version.json" <<'PY'
import json, sys
with open(sys.argv[1]) as source:
    stamp = json.load(source)
print(stamp["commit"], stamp["build"], stamp["channel"], sep="\t")
PY
)"
    IFS=$'\t' read -r CINLUM_STAMP_COMMIT CINLUM_STAMP_BUILD CINLUM_STAMP_CHANNEL <<< "$CINLUM_STAMP_IDENTITY"
    export CINLUM_BUILD_COMMIT="${CINLUM_BUILD_COMMIT:-$CINLUM_STAMP_COMMIT}"
    export CINLUM_BUILD_NUMBER="${CINLUM_BUILD_NUMBER:-$CINLUM_STAMP_BUILD}"
    export CINLUM_BUILD_CHANNEL="${CINLUM_BUILD_CHANNEL:-$CINLUM_STAMP_CHANNEL}"
fi

CARGO_PROFILE="${CINLUM_CARGO_PROFILE:-release}"
PROFILE_DIR="$CARGO_PROFILE"
[[ "$PROFILE_DIR" != dev ]] || PROFILE_DIR=debug
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
BUILD_DIR="$TARGET_DIR/$PROFILE_DIR"

echo "==> Building Cinlum Desktop (Rust + native GPUI, $CARGO_PROFILE)..."
# Keep workspace feature unification aligned with CI tests (notably uniffi/cli),
# and select only the shipped binary as the top-level build target.
cinlum_phase desktop_cargo cargo build --workspace --bin cinlum --profile "$CARGO_PROFILE" --locked
cinlum_phase desktop_source_guard verify_no_debug_bridge "$BUILD_DIR/cinlum"

OS="$(uname -s)"
if [[ "$OS" == "Darwin" ]]; then
    APP_BUNDLE="$BUILD_DIR/Cinlum.app"
    echo "==> Packaging macOS app bundle at ${APP_BUNDLE}..."
    rm -rf "$APP_BUNDLE"
    mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" "$APP_BUNDLE/Contents/Frameworks"

    cinlum_phase desktop_binary_copy cp "$BUILD_DIR/cinlum" "$APP_BUNDLE/Contents/MacOS/Cinlum"
    chmod +x "$APP_BUNDLE/Contents/MacOS/Cinlum"

    # Bundle Info.plist with cinlum:// URL scheme & Retina Metal rendering
    cat > "$APP_BUNDLE/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>Cinlum</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.cinlum.desktop</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Cinlum</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>3.0.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>NSAppTransportSecurity</key>
    <dict>
        <!-- Supports user-configured HTTP media servers; see SECURITY.md. -->
        <key>NSAllowsArbitraryLoads</key>
        <true/>
    </dict>
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key>
            <string>com.cinlum.deeplink</string>
            <key>CFBundleURLSchemes</key>
            <array>
                <string>cinlum</string>
            </array>
        </dict>
    </array>
</dict>
</plist>
PLIST

    cinlum_phase desktop_icon cinlum_macos_icon "$ROOT_DIR/assets/cinlum.png" \
        "$APP_BUNDLE/Contents/Resources/AppIcon.icns" "$TARGET_DIR/.cinlum-cache/icons"

    cinlum_phase desktop_shaders_copy cp -R "$ROOT_DIR/assets/shaders" "$APP_BUNDLE/Contents/Resources/shaders"
    cinlum_phase desktop_bundle_guard verify_no_debug_bridge "$APP_BUNDLE/Contents/MacOS/Cinlum"
    cinlum_phase desktop_notices python3 "$ROOT_DIR/scripts/credits.py" --bundle "$APP_BUNDLE/Contents/Resources" --desktop macos
    cinlum_phase desktop_codesign codesign --force --deep --sign - "$APP_BUNDLE"
    cinlum_phase desktop_verify codesign --verify --deep --strict "$APP_BUNDLE"
    echo "==> macOS GPUI bundle ready: ${APP_BUNDLE}"
else
    cinlum_phase desktop_notices python3 "$ROOT_DIR/scripts/credits.py" --bundle "$BUILD_DIR/licenses" --desktop portable
    echo "==> Desktop binary ready: $BUILD_DIR/cinlum"
    echo "    Include $BUILD_DIR/licenses with the distributed executable."
fi
