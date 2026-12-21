# Building Cinlum

## Repository

| Path | Purpose |
| --- | --- |
| crates/cinlum-core | Server clients, profiles, persistence, library logic, playback coordination |
| crates/cinlum-desktop | Native Rust/GPUI desktop application |
| crates/uniffi-bindgen | Swift and Kotlin binding generator |
| apps/apple | SwiftUI iOS/iPadOS/tvOS applications and XCTest targets |
| apps/android | Kotlin/Compose application, JVM and emulator tests |
| assets | Cinlum artwork, fonts, and playback shaders |
| scripts | Builds, CI checks, versioning, credits, and release packaging |
| licenses | Preserved dependency notices and locked inventories |

Clone the repository and use the exact Rust toolchain from rust-toolchain.toml. Cargo.lock is committed and every build should use locked dependencies. Use scripts/version.py for version changes so all platform versions stay synchronized.

Repository tools require Python 3.11 or later with `tarfile` extraction filters. Stock CPython 3.11 gained this support in 3.11.4. The preflight also accepts builds with the filter backport. Run it before using the tools or running the helper tests.

On Linux, install the build dependencies in scripts/ci/github-linux-deps.sh (review the package list before running a script that invokes sudo). On an Apple silicon Mac running macOS 15 or newer, install the Xcode command line tools and use a native ARM64 terminal. Windows requires the Visual Studio C++ build tools and Windows SDK.

~~~bash
git clone https://github.com/Dwayne1337/cinlum.git
cd cinlum
rustup show
python3 scripts/check_python.py
python3 scripts/version.py check
cargo test --workspace --locked
~~~

## Desktop

~~~bash
# macOS or Linux
bash scripts/build-desktop.sh

# Windows PowerShell
./scripts/build-desktop.ps1

# Static analysis and tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --profile ci -- -D warnings
cargo test --workspace --locked
python3 scripts/check_python.py && python3 -m unittest discover -s scripts/tests -p 'test_*.py' -v
~~~

The desktop executable is target/release/cinlum (cinlum.exe on Windows). macOS additionally produces target/release/Cinlum.app. Include the packaged notices when distributing any binary. If you distribute a Linux or Windows binary built directly with Cargo, include the [Inter copyright and SIL Open Font License](../assets/typography/licenses/Inter-OFL.txt) alongside it. Local builds need a compatible libmpv for native playback. Set `CINLUM_LIBMPV_PATH` to the library file to override automatic discovery. The release packaging step bundles it.

The debug bridge is opt-in:

~~~bash
cargo build --locked -p cinlum-desktop --features debug-bridge --bins
~~~

This builds both Cinlum and `cinlumctl`. Keep them together for the desktop test drivers.
List supported commands offline, then launch Cinlum with a private bridge directory.

~~~bash
target/debug/cinlumctl commands
export VELORRA_DEBUG_DIR="$(mktemp -d)"
target/debug/cinlum --background &
target/debug/cinlumctl ping
target/debug/cinlumctl state
target/debug/cinlumctl home
target/debug/cinlumctl resize '{"width":960,"height":540}'
target/debug/cinlumctl quit
~~~

Send any listed bridge command as `cinlumctl NAME [JSON]`. The original `action NAME [JSON]`
form also accepts extension commands. Use `-` for a JSON object on stdin. The CLI supplies
`action` and `id`. During video playback, use `cinlumctl player pip` to enter or leave
picture-in-picture and `cinlumctl player seek_forward` to seek. Run
`python3 scripts/tests/desktop_pip.py target/debug/cinlum target/debug/cinlumctl`
with FFmpeg and libmpv to check playback through both transitions using generated media.

Pass `--dir PATH` when the bridge directory is not in `VELORRA_DEBUG_DIR`. The client correlates
responses by request ID, writes commands atomically, supports `--timeout MS` and `--compact`, and emits JSON on
stdout. The bridge remains disabled in production packages.

Production packaging rejects debug-bridge markers. Velorra's VELORRA_DEBUG_DIR, VELORRA_BACKGROUND, and VELORRA_WINDOW_SIZE are developer controls, not user-facing settings. Use a disposable profile for UI automation.

On macOS, run `python3 scripts/tests/desktop_media_menu.py` after the debug build to check card actions, keyboard navigation, queueing, compact windows and Watchlist filters. The test uses a disposable profile and a local Plex fixture. It checks that a rejected match or unmatch preserves Watchlist actions and that a restart during a delayed rematch keeps the old title unavailable until Plex returns the selected match. It also simulates Plex applying an HTTP 202 request after a successful retry and checks that the menu and detail page still require the latest match after restart. Pass a binary path as the first argument for a different build profile. With ffmpeg and libmpv installed, append `--native` after the binary path to check that a failed stream remains queued until a successful retry.

## Apple apps

Use a current Xcode release with iOS/tvOS 17+ SDKs and the ARM Rust targets. XcodeGen creates the project from apps/apple/project.yml. The pinned MPVKit package is resolved by Xcode. Apple build scripts pin `CARGO_TARGET_DIR` to this checkout’s `target/` directory so binding generation, Swift diagnostics and Xcode all use the same Rust libraries.

~~~bash
brew install xcodegen
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
rustup target add aarch64-apple-tvos aarch64-apple-tvos-sim

bash scripts/build-ios.sh simulator
bash scripts/build-ios.sh device
bash scripts/build-tvos.sh simulator
bash scripts/build-tvos.sh device

# XCTest on an isolated simulator requires an Apple silicon Mac (arm64)
bash scripts/ci/github-apple.sh iOS simulator iPhone
bash scripts/ci/github-apple.sh iOS simulator iPad
bash scripts/ci/github-apple.sh tvOS simulator AppleTV
~~~

The CI scripts create and remove their own simulator. They reject a successful test command that reports zero executed tests. Unsigned device compilation proves the source builds for the device architecture; it does not install an application on a physical iPhone.

For a signed local build, open the generated Cinlum.xcodeproj and choose your development team. Keep signing certificates, provisioning profiles, credentials, and server data out of Git.

**Scan LAN on iPhone and iPad** uses UDP broadcast for Jellyfin and Emby discovery. The iOS target requests [Apple’s multicast networking entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.networking.multicast). For a signed device build, request approval from Apple for your team, enable Multicast Networking on the app identifier and regenerate the provisioning profile. Allow Local Network access on the device. Unsigned CI builds cannot verify these permissions. If discovery is unavailable, you can still enter your server URL manually.

iPhone/iPad playback uses the pinned LGPL MPVKit build. scripts/apple-codecs.py builds the additional FFmpeg codec objects in DerivedData from a pinned source revision. Apple source/relink information is recorded in the third-party notices. To change the linked media build, edit the package pin, regenerate the project, and rebuild.

To enable playback diagnostics in Xcode, add `CINLUM_PLAYBACK_CHECK` to **Active Compilation Conditions** (`SWIFT_ACTIVE_COMPILATION_CONDITIONS`) for the Cinlum-iOS target’s run configuration and rebuild the app. Then add `--cinlum-format-check` under **Edit Scheme → Run → Arguments Passed On Launch** and run the rebuilt app. The diagnostic samples media only from configured Plex servers and can trigger transcoding and network traffic. Normal builds and public CI exclude this diagnostic.

## Android

Use JDK 17, the checked-in Gradle 9.9.4 wrapper, Android SDK 37.1, build-tools 36.0.0, and NDK 28.2.13676358.

~~~bash
sdkmanager "platforms;android-37.1" "build-tools;36.0.0" "ndk;28.2.13676358"
rustup target add aarch64-linux-android x86_64-linux-android
bash scripts/build-android.sh :app:testDebugUnitTest :app:lintDebug
~~~

Set ANDROID_HOME for a nonstandard SDK path, or configure an ignored local.properties in Android Studio. Gradle builds the Rust library and generated Kotlin bindings before compiling the application. For an ARM-only development build, add -PcinlumAbis=arm64-v8a.

The JVM tests exercise generated bindings against the native host library, temporary SQLite data, and local HTTP fixtures. The app targets API 37 and requires Android 13 (API 33) or newer. For minimum-version tests, boot a Pixel 7 with the Android 13 Google APIs image in Android Studio Device Manager. Use the ABI of the emulator, for example arm64-v8a on Apple silicon or x86_64 on Intel.

~~~bash
cd apps/android
./gradlew -PcinlumAbis=x86_64 :app:connectedDebugAndroidTest
~~~

## Assets and dependency changes

The logo's source geometry is in assets/cinlum.svg. Regenerate Apple and desktop raster icons on macOS with:

~~~bash
swift scripts/generate-icons.swift
~~~

The Android vector and adaptive foreground use the same geometry. Inter fonts keep their SIL Open Font License. Retain the notices embedded in shader sources.

When dependencies change, update the appropriate lockfiles and regenerate credits:

~~~bash
python3 scripts/credits.py --write
python3 scripts/credits.py --check
~~~

Review new licenses and source pins along with the dependency change. [CREDITS.md](../CREDITS.md) explains the inventories.

## Version changes

~~~bash
python3 scripts/version.py set 1.1.0
python3 scripts/version.py check
~~~

This updates VERSION, Cargo workspace/lockfile entries, Android versions, Apple target versions, and desktop bundle metadata together. A release-only stamp adds the channel and unique build number without making a commit back to main.
