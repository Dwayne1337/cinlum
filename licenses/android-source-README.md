# Android runtime source bundle

This directory accompanies the exact Cinlum release source. `manifest.json`
maps every resolved Android runtime component to its source, or records that
the component contains dependency metadata or no executable code. Every archive
has a pinned download URL, byte size, and SHA-256. The release collector rejects
missing sources, changed bytes, and runtime dependencies absent from the review.
Google's Gitiles service assigns fresh timestamps to downloaded tar members.
For its graphics-path archive, the collector first verifies every original file
against committed byte-size, mode, and SHA-256 records, then writes a deterministic
USTAR with neutral timestamps/ownership. That entry's archive hash describes the
normalized `.tar` shipped here. All original source bytes are preserved; an
unknown, changed or missing file fails collection.

## Contents

- `maven/` contains the exact published Java/Kotlin source JARs for the resolved
  runtime versions, from Google Maven or Maven Central. A source JAR is a ZIP
  archive. Sources include AndroidX, Compose, Media3, Coil, Kotlin, coroutines,
  OkHttp, Okio, Guava, and the other runtime libraries listed in the manifest.
- `upstream/jna-5.19.1/` contains the pinned full JNA source tree, including
  `native/`, its bundled `native/libffi/`, Java source, original build scripts,
  and upstream licenses. The archive also preserves JNA's upstream prebuilt
  release/test inputs. The Android native binaries recorded in that revision
  match the original resolved JNA AAR for both Cinlum ABIs; Gradle strips debug
  symbols while packaging Cinlum. JNA offers Apache-2.0 OR LGPL-2.1-or-later;
  Cinlum uses the Apache-2.0 option and retains both original license texts.
- `upstream/graphics-path-1.1.0/` contains the AndroidX module source at the
  release revision linked by Google's graphics-path 1.1.0 release notes. This
  includes the C++ implementation, headers, symbol map, CMakeLists.txt, module
  build.gradle and Kotlin sources. Every published Kotlin source file matches
  that revision byte-for-byte. The native source uses AOSP Apache-2.0 headers.
- `upstream/rustls-platform-verifier-0.2.0/` contains the pinned repository
  source associated with the Rust Android-support package: its Kotlin verifier,
  Gradle project, manifest/resource generation inputs, and Android release
  scripts. The source manifest separately pins the Maven artifact repository
  revision and verifies the distributed AAR's hash through the dependency
  inventory. No source JAR is published for this internal support AAR.

The 40 metadata-only runtime components contribute version constraints or
platform/variant selection, without binary artifacts. The Guava
`listenablefuture:9999.0-empty-to-avoid-conflict-with-guava` compatibility JAR
contains no class, DEX, or native files and has no published source JAR. Seven
AndroidX compatibility source JARs are also intentionally empty; their resolved
binary archives contain no executable code. These cases are explicit records,
not silently skipped downloads. Test-only Android dependencies are documented
in the main license inventory but are not part of this runtime source bundle.

## Rebuild or modify

Cinlum's own Kotlin, resources, Gradle files and wrapper are under
`apps/android/` in the enclosing source release. Its Rust core and UniFFI
generator are under `crates/`; all locked Rust dependency source is under
`vendor/` with an offline Cargo configuration. Follow `docs/BUILDING.md` in that
release for the JDK, Android SDK/NDK and Rust toolchain, then use Gradle to rebuild
the app with your own signing identity. No distributor signing key is needed to
modify, build, or install a separately signed copy.

For JVM dependency changes, unpack the matching source JAR. The exact upstream
POMs, dependency declarations and licenses are preserved under
`licenses/android/` in the enclosing release. Publish the rebuilt dependency to
a local Maven repository or use Gradle dependency substitution, and rebuild the
app. The archive is source access, not an assertion that all upstream library
builds are bit-for-bit reproducible with a newer JDK or Android SDK.

For OkHttp Android 5.5.1, extract the archive in `upstream/okhttp-5.5.1/`
and build the Android variant from the included Gradle project. The Maven
source JAR omits the Public Suffix List asset. Keep the upstream module's
`okhttp/src/androidMain/assets/PublicSuffixDatabase.list` in the Android
source set and verify that the rebuilt AAR contains
`assets/PublicSuffixDatabase.list`. The archive also includes the source list
and MPL 2.0 notice under `okhttp/src/jvmTest/resources/okhttp3/internal/publicsuffix/`
and the Kotlin generator under `okhttp/src/jvmTest/kotlin/okhttp3/internal/publicsuffix/`.

For JNA native changes, extract its upstream archive and follow
`www/AndroidDevelopmentEnvironment.md` and `native/Makefile`; its `build.xml`
assembles JNA. Keep the Java and native JNA versions together. For graphics-path,
the native target is `androidx.graphics.path` in `src/main/cpp/CMakeLists.txt`;
`build.gradle` supplies the original compiler flags and NDK/Gradle integration.
The full AndroidX build tree for the recorded revision is available at the
immutable repository URL in the manifest. For the Rustls verifier, the archive's
`android/` Gradle project and `ci/package_android_release.sh` rebuild its AAR;
its Rust-side integration and resource generator are included as source too.
Replace the rebuilt AAR/JNI outputs for both `arm64-v8a` and `x86_64`, then rebuild
Cinlum. The release packager checks that the APK ships exactly the native
libraries accounted for by this source manifest.

Android platform codecs and SDK/NDK/compiler components are build or system
prerequisites. Cinlum's Android APK does not ship MPVKit or FFmpeg. Compose's
inspector JNI library is tooling inside an inspector JAR and is absent from the
release APK. Apple framework binaries remain outside the public release scope.

## Maintenance

When a runtime coordinate or artifact hash changes, review its exact source and
update `licenses/android-source.json`. Keep native source revisions and source
archive hashes explicit; a newly added native library needs its own entry.
`python3 scripts/android-source.py --check` validates inventory coverage without
network access. `--bundle DESTINATION` downloads and verifies every required
archive, with an optional `--cache DIRECTORY`. `--verify-apk FILE` rejects native
libraries outside the reviewed release set. License and copyright notices stay
under their original terms; this bundle does not relicense upstream components.
