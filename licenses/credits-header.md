# Cinlum credits

Cinlum is made possible by the work of the projects and contributors below.
The application's own code is distributed under **GPL-3.0-only**; third-party
code, fonts, icons, and shaders keep their original licenses. Full notices are
included in [licenses](licenses/) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Project origins

Cinlum is maintained by [Dwayne1337](https://github.com/Dwayne1337) and contributors.
The original code was written by [edde746](https://github.com/edde746) and contributors.
Cinlum contributors developed the native Rust, SwiftUI, and Kotlin implementation
and prepared the independently branded release on **12 December 2026**.
The original contributions remain covered by GPL-3.0-only. The bundled
[Velorra notices](licenses/rust/velorra-0.3.0/THIRD_PARTY_NOTICES.md) document
the upstream source history.

## Application foundations

| Project | Used for | License / attribution |
| --- | --- | --- |
| [Rust](https://www.rust-lang.org/) and [Cargo](https://doc.rust-lang.org/cargo/) | Shared engine and desktop implementation; build and dependency tooling | MIT / Apache-2.0; individual standard-library notices remain applicable |
| [GPUI / Zed](https://github.com/zed-industries/zed/tree/344bcda06a42124147911e689684d48a8853ef6b/crates/gpui) | Native desktop rendering, text, windows, and input | Apache-2.0; `gpui-pre` snapshot packages 0.3.16 |
| [Velorra](https://github.com/Dwayne1337/velorra/tree/b4a292ec669583d6a643e47f16d1c6d056979ee8) | Shared desktop UI components | GPL-3.0-only, with preserved GPUI, Lucide, and Feather notices |
| [UniFFI](https://github.com/mozilla/uniffi-rs) | Rust bindings for Swift and Kotlin | MPL-2.0 |
| [Tokio](https://tokio.rs/), [Reqwest](https://github.com/seanmonstar/reqwest), [Rustls](https://rustls.dev/) | Asynchronous work, HTTP, and TLS | See the exact package licenses below |
| [Serde](https://serde.rs/) and [SQLite](https://sqlite.org/) / [Rusqlite](https://github.com/rusqlite/rusqlite) | Serialization and local storage | MIT / Apache-2.0 bindings; SQLite is public domain |
| [Swift / SwiftUI](https://developer.apple.com/swift/) and Apple SDK frameworks | Native iPhone, iPad, and Apple TV interfaces and platform integration | Swift toolchain: Apache-2.0 with Runtime Library Exception; platform frameworks are provided under Apple's SDK terms |
| [Kotlin](https://kotlinlang.org/), [AndroidX](https://developer.android.com/jetpack/androidx), and [Jetpack Compose](https://developer.android.com/compose) | Native Android interface and lifecycle | Apache-2.0 |
| [Coil](https://github.com/coil-kt/coil) | Android image loading | Apache-2.0 |
| [JNA](https://github.com/java-native-access/jna) | Android/JVM native access used by UniFFI | Apache-2.0 OR LGPL-2.1-or-later; bundled native libffi has its own notices |
| [AndroidX graphics-path](https://developer.android.com/jetpack/androidx/releases/graphics) | Native C++ path iteration used by Compose | Apache-2.0; original AOSP source headers and native build recipe are preserved |

## Media playback

| Project | Used for | Source and license |
| --- | --- | --- |
| [mpv / libmpv](https://mpv.io/) | Desktop native video and audio playback | A separately installed runtime on desktop; its actual build options determine its GPL/LGPL license |
| [MPVKit](https://github.com/mpvkit/MPVKit/tree/98c3453e252922e3136422da3fbb2e341ed9edc8) | iPhone/iPad native playback frameworks | Pinned LGPL package; `1.1.0-n9.0.2`, commit `98c3453e252922e3136422da3fbb2e341ed9edc8` |
| [FFmpeg](https://github.com/FFmpeg/FFmpeg/tree/946fcce07b6dcd0331c8cc609192aeff5e1924f8) | Demuxing, decoding, and media processing | `n9.0.2`; the additional iOS codec build uses LGPLv3 with no GPL components enabled |
| [dav1d](https://code.videolan.org/videolan/dav1d) and MPVKit's native dependencies | AV1 decoding and the rendering/subtitle stack | Framework checksums and pinned build recipes are recorded under `licenses/apple`; Apple binary publication awaits complete source verification |
| [AndroidX Media3 / ExoPlayer](https://github.com/androidx/media) | Android playback | Apache-2.0 |
| [AVFoundation / AVKit](https://developer.apple.com/av-foundation/) | Apple compatibility streams and TV playback | Apple platform frameworks, not redistributed as Cinlum source |

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for source availability and
rebuilding/relinking the iOS libraries. Merely including a license text does not
replace a distributor's obligation to provide the corresponding sources.

## Fonts, shaders, and interface artwork

| Component | Creator / source | License |
| --- | --- | --- |
| Inter regular, medium, semibold, and bold | [The Inter Project Authors](https://github.com/rsms/inter); static instances from Google Fonts, optical size 14 | SIL Open Font License 1.1; [verbatim notice](licenses/assets/Inter-OFL.txt) |
| Anime4K AutoDownscalePre x2 | [Anime4K](https://github.com/bloc97/Anime4K) | [The Unlicense](licenses/assets/Anime4K_AutoDownscalePre_x2-NOTICE.txt) (public domain) |
| Anime4K statistics, clamp, restore and upscale shaders | [bloc97](https://github.com/bloc97/Anime4K), copyright 2019–2021 | MIT; original copyright and permission headers retained |
| ArtCNN shaders | [Joao Chrisostomo and Kacper Michajłow](https://github.com/Artoriuz/ArtCNN), copyright 2024 | MIT; original copyright and permission headers retained |
| NVIDIA Image Scaling / NVScaler v1.0.2 | NVIDIA Corporation & Affiliates, copyright 2022; mpv port by [agyild](https://github.com/agyild) | MIT; original shader notice retained |
| Lucide and Feather icons embedded by Velorra | Lucide Icons and Contributors; Cole Bemis | ISC / MIT; notices shipped with the pinned Velorra dependency |
| Cinlum name and C/play artwork | Cinlum project | New Cinlum identity; see [TRADEMARKS.md](TRADEMARKS.md) |

Apple platforms use their native system font; Cinlum does not redistribute the
Apple font files. Unused legacy service logos have been removed from the source
tree; service names below identify interoperability, not bundled artwork.

## Compatible services and protocols

Cinlum connects to user-provided **Plex**, **Jellyfin**, and **Emby** servers.
Integrations and metadata paths also refer to **Trakt**, **AniList**,
**MyAnimeList**, **Simkl**, **MDBList**, **TMDB**, and **Seerr** where implemented.
These names belong to their respective owners. Cinlum is independent of those
services; compatibility does not imply affiliation, endorsement, redistribution
of their server software, or a license to their trademarks. Users supply their
own accounts, servers, and media.

## Development and test tooling

Builds use Cargo/rustup, rustfmt, Clippy, Python 3, Xcode/XcodeGen, Swift's compiler,
Gradle, the Android Gradle Plugin, Android SDK/NDK tools, and GitHub Actions.
Tests additionally use Rust test libraries, Python unittest, XCTest/XCUITest,
JUnit, and Android testing libraries. The Gradle wrapper retains its Apache-2.0
notice. CI and releases additionally use [Gitleaks 8.30.1](https://github.com/gitleaks/gitleaks/tree/v8.30.1)
for secret scanning, [cargo-audit and RustSec](https://github.com/RustSec/rustsec)
for dependency advisories, [actionlint](https://github.com/rhysd/actionlint)
for workflow validation, and GitHub's artifact attestations for build provenance.
The exact action revisions are listed below. These are build services and tools;
they are not shipped as application code. Windows resource generation uses the
locked `winresource` package credited in the Rust inventory.

[CodeRabbit](https://www.coderabbit.ai/oss) provides hosted pull-request review
and explicitly requested source-security analysis. It is a development service,
not redistributed application code. Cinlum's independently written review
configuration follows T3 Code's use of automatic reviews and path-specific
project guidance; the [review guide](docs/CODERABBIT.md) records the source
reference and service limits.

### Contributor workflow references

Cinlum's independently implemented Python automation follows the public T3 Code
PR-size policy and Mitchell Hashimoto's file-backed vouch format. Its takeover
queue follows Theo Browne's contributor-preserving continuation model. These
references do not provide or imply access to T3's private agent/landing service.
The upstream MIT notices are preserved with source revisions and SHA-256 hashes
in [licenses/tooling/sources.json](licenses/tooling/sources.json).

| Reference | Used for | Original notice |
| --- | --- | --- |
| [T3 Code](https://github.com/pingdotgg/t3code/tree/4480110b5758633c2d736cccca4bec050bc4a3d3) | PR-size thresholds, mixed/test-only counting, trust and takeover label vocabulary | Copyright 2026 T3 Tools Inc.; [MIT](licenses/tooling/t3code-MIT.txt) |
| [tstack](https://github.com/t3dotgg/tstack/tree/1b7c50ecfdd85154180fa0282a75a7f635ea451e) | Preserving authorship and credit when continuing a contributor's PR | Copyright 2026 Theo Browne; [MIT](licenses/tooling/tstack-MIT.txt) |
| [vouch](https://github.com/mitchellh/vouch/tree/d66fa29a64600490892131ad87597c30c91fcac4) | Interoperable `.github/VOUCHED.td` registry and trust classification | Copyright 2026 Mitchell Hashimoto; [MIT](licenses/tooling/vouch-MIT.txt) |

## Android dependencies

Android's direct and transitive resolved packages, versions, declared licenses,
and notices are listed in [licenses/android-dependencies.json](licenses/android-dependencies.json).
This inventory includes the Kotlin/AndroidX libraries, Media3, Coil, JNA/libffi,
and rustls-platform-verifier. Test-only libraries remain identified separately
in the Gradle build file.

Release source archives include the exact runtime Maven source JARs and pinned
native source/build trees for JNA/libffi, graphics-path, and the Rustls Android
verifier. The reviewed URLs, hashes, byte sizes, and explicit empty/metadata-only
exceptions are in [licenses/android-source.json](licenses/android-source.json).
The [source-bundle guide](licenses/android-source-README.md) explains rebuilding
and replacing those components. The Android package gate checks that every
shipped native library is covered by this inventory.

The Rust 1.100.1 standard-library attribution inventory is retained in
[licenses/rust-std/COPYRIGHT-library.html](licenses/rust-std/COPYRIGHT-library.html).
