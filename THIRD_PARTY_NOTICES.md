# Third-party notices and corresponding source

Cinlum's own code is distributed under **GPL-3.0-only**. The complete, unmodified
GNU GPL version 3 is in [LICENSE](LICENSE). Third-party works keep their own
license terms, copyright notices, warranty disclaimers, and attribution.

## What is included

- [CREDITS.md](CREDITS.md) identifies the project origins, libraries, media stack,
  fonts, shaders, interoperable services, tooling, and every locked Rust package.
- [licenses/rust-dependencies.json](licenses/rust-dependencies.json) records exact
  Rust package versions, source checksums/revisions, declared license expressions,
  and SHA-256 hashes for their verbatim notices. It covers every target in Cargo's
  locked graph, including build and test dependencies, so each binary uses a subset.
- `licenses/rust/` contains license/copyright/notice files copied from the exact
  resolved crate distributions, including embedded native-library notices.
- `licenses/upstream/` contains notices that crate archives omitted. Their pinned
  upstream URLs and hashes are recorded in `licenses/upstream-sources.json`.
  Where an old upstream package itself provides no separate text, its declared
  authors and license are preserved explicitly alongside a clearly identified
  standard license reference. Copyright years or missing notices are not invented.
- `licenses/assets/` preserves the bundled font and shader notices.
- `licenses/apple/` records the pinned Apple media package, its framework archive
  checksums, and immutable build-recipe revisions. It is not a completeness
  certification for those binary frameworks' corresponding sources.
- `licenses/android-dependencies.json` and `licenses/android/` identify Android's
  resolved runtime/test libraries and their notices. Test-only components are
  recorded but are not shipped in release APKs.
- `licenses/rust-std/` contains the pinned Rust standard library's attribution
  inventory. `licenses/standard/` contains clearly identified reference texts
  for licenses declared by dependency manifests.

Some dependencies offer several licenses. The original expression is preserved
instead of replacing it with Cinlum's GPL license. A license identifier alone
does not replace the required full text or copyright notice.

## Upstream project

Cinlum is based on GPL-3.0-only code by edde746 and contributors. The native
implementation, branding, packaging, and release system are subsequent changes
prepared for public release on 12 December 2026. See [CREDITS.md](CREDITS.md)
for attribution and the bundled Velorra notices for the source history.

## Android runtime sources

The matching source release includes an `android-source/` directory. Its manifest
maps the locked runtime graph to exact Maven Java/Kotlin source archives and
immutable native/upstream source trees, with download URLs, byte sizes, and
SHA-256 hashes. JNA's native/libffi sources and build scripts, AndroidX
graphics-path's C++/CMake/Gradle module, and the Rustls verifier's Kotlin/Gradle
project are included. Cinlum uses JNA's Apache-2.0 license option and preserves
both original offered license texts. Native graphics-path's original AOSP
copyright/license headers are also included in the notices.

The Rust core and all locked Cargo dependencies are in the same source release.
Android SDK/NDK and platform media codecs remain system/build prerequisites;
the APK does not contain MPVKit or FFmpeg. Metadata-only and executable-empty
compatibility artifacts are recorded explicitly, and test-only dependency
sources are outside the runtime bundle. See
[licenses/android-source-README.md](licenses/android-source-README.md) for source
locations and rebuild/replacement instructions. The collector fails if a
required source is missing or its bytes change, and release packaging checks
that the APK's native libraries match the reviewed source coverage.

## Apple media libraries and relinking

iPhone and iPad build against MPVKit's **LGPL** product, not its `-GPL` product,
at commit `98c3453e252922e3136422da3fbb2e341ed9edc8` (`1.1.0-n9.0.2`).
The package includes static frameworks. Its upstream build scripts and patches
are part of the corresponding-source inputs, together with the actual versions
of the libraries they compile. FFmpeg's additional Cinlum codec build is pinned
to commit `946fcce07b6dcd0331c8cc609192aeff5e1924f8` (`n9.0.2`), and its local
build instructions are in `scripts/apple-codecs.py`. Cinlum enables version 3
but does not enable FFmpeg's GPL or nonfree build switches.

To rebuild or relink a modified library:

1. Obtain the source archive accompanying the exact Cinlum release. It includes
   vendored Rust dependencies and Android runtime sources. The MPVKit checkout
   and complete Apple relink inputs are outside this archive.
2. Separately check out [MPVKit](https://github.com/mpvkit/MPVKit) at the
   revision pinned in that release's `apps/apple/project.yml`. Obtain the
   matching dependency sources and build MPVKit with your changes. Its
   `Makefile` and `Sources/BuildScripts` describe its dependency/build inputs.
3. Change the MPVKit package reference in `apps/apple/project.yml` to the local
   rebuilt package, or update its binary targets to the rebuilt XCFrameworks.
4. Run `scripts/build-ios.sh simulator` or `scripts/build-ios.sh device` to rebuild
   Cinlum and its Rust bridge against those libraries. Install device builds with
   your own signing identity and provisioning profile.

The GPL and LGPL texts accompany the app. A binary distributor must also make
the corresponding library/application source and the material needed to relink
available under the applicable license. The fact that the application is open
source does not by itself establish that an upstream binary framework's source
bundle is complete. Release preparation must verify the exact native component
sources before publishing a prebuilt iOS binary. App Store and signing rules do
not replace these license requirements.

The current GitHub release workflow publishes desktop and Android artifacts.
Apple simulator/device builds and tests run in CI; the workflow does not publish
prebuilt iOS or tvOS binaries as GitHub Release assets until the native source
and relink materials have been verified.

## Desktop media runtime

Desktop installers include dynamically loaded mpv and its dependencies.
The Windows package records the [mpv-winbuild](https://github.com/zhongfly/mpv-winbuild)
archive, build run and mpv revision in `licenses/mpv-build.txt`. Linux records
Ubuntu source package URLs in `licenses/media-sources.json` alongside package
copyright files. macOS includes Homebrew formulae and available notices under
`Contents/Resources/media`. See [the packaging script](scripts/desktop_installers.py)
for library selection and modifications. The installer and updater use
[Velopack](https://github.com/velopack/velopack).

## Maintaining this inventory

`python3 scripts/credits.py --write` refreshes the Rust inventory and notices from
`Cargo.lock`; `--check` verifies them without modifying tracked files. Missing
license declarations or unresolved texts fail the command. Do not copy generic
license templates over an upstream author's copyright notice.

`python3 scripts/credits.py --bundle <staging-directory>` verifies the inventory
and copies the project license, copyright, credits, this notice, and all preserved
license files into a distribution. Keep the directory structure intact so that
the relative links in the credits continue to work.
