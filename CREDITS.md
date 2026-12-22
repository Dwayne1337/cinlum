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
| [mpv / libmpv](https://mpv.io/) | Desktop native video and audio playback | Bundled with desktop installers. See each build’s media notices and corresponding source links |
| [MPVKit](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) | iPhone/iPad native playback frameworks | Pinned LGPL package; `1.1.1`, commit `a92e5605ec66108cb9d11ec8e5d9165feba0b255` |
| [FFmpeg](https://github.com/FFmpeg/FFmpeg/tree/74e4393595cf2b5857f0da925c4e0dd74ea306e5) | Demuxing, decoding, and media processing | `n9.1`; the additional iOS codec build uses LGPLv3 with no GPL components enabled |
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

## Complete Rust dependency inventory

This build resolves **790 third-party Rust packages**. The list includes
platform-specific, build, and test dependencies; an individual binary uses a subset.
Versions and declared license expressions come from the locked source manifests.
Multiple license choices remain choices; this list does not relicense dependencies.

<details>
<summary>All locked Rust packages and their licenses</summary>

| Package | Version | Upstream license | Notices |
| --- | --- | --- | --- |
| [accesskit](https://github.com/AccessKit/accesskit) | 0.25.2 | MIT OR Apache-2.0 | [Texts](licenses/upstream/accesskit-0.25.2/LICENSE-APACHE) |
| [accesskit_atspi_common](https://github.com/AccessKit/accesskit) | 0.21.2 | MIT OR Apache-2.0 | [Texts](licenses/upstream/accesskit_atspi_common-0.21.2/LICENSE-APACHE) |
| [accesskit_consumer](https://github.com/AccessKit/accesskit) | 0.39.3 | MIT OR Apache-2.0 | [Texts](licenses/upstream/accesskit_consumer-0.39.3/LICENSE-APACHE) |
| [accesskit_macos](https://github.com/AccessKit/accesskit) | 0.27.3 | MIT OR Apache-2.0 | [Texts](licenses/upstream/accesskit_macos-0.27.3/LICENSE-APACHE) |
| [accesskit_unix](https://github.com/AccessKit/accesskit) | 0.24.2 | MIT OR Apache-2.0 | [Texts](licenses/upstream/accesskit_unix-0.24.2/LICENSE-APACHE) |
| [accesskit_windows](https://github.com/AccessKit/accesskit) | 0.35.3 | MIT OR Apache-2.0 | [Texts](licenses/upstream/accesskit_windows-0.35.3/LICENSE-APACHE) |
| [addr2line](https://github.com/gimli-rs/addr2line) | 0.27.1 | Apache-2.0 OR MIT | [Texts](licenses/rust/addr2line-0.27.1/LICENSE-APACHE) |
| [adler2](https://github.com/oyvindln/adler2) | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | [Texts](licenses/rust/adler2-2.0.1/LICENSE-0BSD) |
| [aes](https://github.com/RustCrypto/block-ciphers) | 0.8.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/aes-0.8.4/LICENSE-APACHE) |
| [ahash](https://github.com/tkaitchuck/ahash) | 0.8.17 | MIT OR Apache-2.0 | [Texts](licenses/rust/ahash-0.8.17/LICENSE-APACHE) |
| [aho-corasick](https://github.com/BurntSushi/aho-corasick) | 1.1.5 | Unlicense OR MIT | [Texts](licenses/rust/aho-corasick-1.1.5/COPYING) |
| [aligned](https://github.com/rust-embedded-community/aligned) | 0.4.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/aligned-0.4.3/LICENSE-APACHE) |
| [aligned-vec](https://github.com/sarah-ek/aligned-vec/) | 0.6.4 | MIT | [Texts](licenses/rust/aligned-vec-0.6.4/LICENSE) |
| [allocator-api2](https://github.com/zakarumych/allocator-api2) | 0.2.22 | MIT OR Apache-2.0 | [Texts](licenses/rust/allocator-api2-0.2.22/LICENSE-APACHE) |
| [android_system_properties](https://github.com/nical/android_system_properties) | 0.1.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/android_system_properties-0.1.7/LICENSE-APACHE) |
| [anstyle](https://github.com/rust-cli/anstyle.git) | 1.0.15 | MIT OR Apache-2.0 | [Texts](licenses/rust/anstyle-1.0.15/LICENSE-APACHE) |
| [anyhow](https://github.com/dtolnay/anyhow) | 1.0.105 | MIT OR Apache-2.0 | [Texts](licenses/rust/anyhow-1.0.105/LICENSE-APACHE) |
| [arbitrary](https://github.com/rust-fuzz/arbitrary/) | 1.5.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/arbitrary-1.5.0/LICENSE-APACHE) |
| [arg_enum_proc_macro](https://github.com/lu-zero/arg_enum_proc_macro) | 0.3.4 | MIT | [Texts](licenses/rust/arg_enum_proc_macro-0.3.4/LICENSE) |
| [arrayref](https://github.com/droundy/arrayref) | 0.3.9 | BSD-2-Clause | [Texts](licenses/rust/arrayref-0.3.9/LICENSE) |
| [arrayvec](https://github.com/bluss/arrayvec) | 0.7.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/arrayvec-0.7.9/LICENSE-APACHE) |
| [as-raw-xcb-connection](https://github.com/psychon/as-raw-xcb-connection) | 1.0.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/as-raw-xcb-connection-1.0.1/LICENSE-APACHE) |
| [as-slice](https://github.com/japaric/as-slice) | 0.2.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/as-slice-0.2.1/LICENSE-APACHE) |
| [ash](https://github.com/ash-rs/ash) | 0.38.0+1.3.281 | MIT OR Apache-2.0 | [Texts](licenses/rust/ash-0.38.0+1.3.281/LICENSE-APACHE) |
| [ashpd](https://github.com/bilelmoussaoui/ashpd) | 0.13.13 | MIT | [Texts](licenses/rust/ashpd-0.13.13/LICENSE) |
| [askama](https://github.com/askama-rs/askama) | 0.16.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/askama-0.16.1/LICENSE-APACHE) |
| [askama_derive](https://github.com/askama-rs/askama) | 0.16.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/askama_derive-0.16.1/LICENSE-APACHE) |
| [askama_macros](https://github.com/askama-rs/askama) | 0.16.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/askama_macros-0.16.1/LICENSE-APACHE) |
| [askama_parser](https://github.com/askama-rs/askama) | 0.16.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/askama_parser-0.16.1/LICENSE-APACHE) |
| [async-broadcast](https://github.com/smol-rs/async-broadcast) | 0.7.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/async-broadcast-0.7.2/LICENSE-APACHE) |
| [async-channel](https://github.com/smol-rs/async-channel) | 2.5.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-channel-2.5.0/LICENSE-APACHE) |
| [async-compat](https://github.com/smol-rs/async-compat) | 0.2.7 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-compat-0.2.7/LICENSE-APACHE) |
| [async-compression](https://github.com/Nullus157/async-compression) | 0.4.54 | MIT OR Apache-2.0 | [Texts](licenses/rust/async-compression-0.4.54/LICENSE-APACHE) |
| [async-executor](https://github.com/smol-rs/async-executor) | 1.14.1 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-executor-1.14.1/LICENSE-APACHE) |
| [async-fs](https://github.com/smol-rs/async-fs) | 2.3.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-fs-2.3.0/LICENSE-APACHE) |
| [async-io](https://github.com/smol-rs/async-io) | 2.7.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-io-2.7.0/LICENSE-APACHE) |
| [async-lock](https://github.com/smol-rs/async-lock) | 3.5.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-lock-3.5.0/LICENSE-APACHE) |
| [async-net](https://github.com/smol-rs/async-net) | 2.0.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-net-2.0.0/LICENSE-APACHE) |
| [async-process](https://github.com/smol-rs/async-process) | 2.6.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-process-2.6.0/LICENSE-APACHE) |
| [async-recursion](https://github.com/dcchut/async-recursion) | 1.2.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/async-recursion-1.2.0/LICENSE-APACHE) |
| [async-signal](https://github.com/smol-rs/async-signal) | 0.2.15 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-signal-0.2.15/LICENSE-APACHE) |
| [async-task](https://github.com/smol-rs/async-task) | 4.8.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/async-task-4.8.0/LICENSE-APACHE) |
| [async-trait](https://github.com/dtolnay/async-trait) | 0.1.92 | MIT OR Apache-2.0 | [Texts](licenses/rust/async-trait-0.1.92/LICENSE-APACHE) |
| [atomic-waker](https://github.com/smol-rs/atomic-waker) | 1.1.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/atomic-waker-1.1.2/LICENSE-APACHE) |
| [atspi](https://github.com/odilia-app/atspi) | 0.29.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/atspi-0.29.0/LICENSE-APACHE2.txt) |
| [atspi-common](https://github.com/odilia-app/atspi) | 0.13.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/atspi-common-0.13.0/LICENSE-APACHE2.txt) |
| [atspi-proxies](https://github.com/odilia-app/atspi) | 0.13.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/atspi-proxies-0.13.0/LICENSE-APACHE2.txt) |
| [autocfg](https://github.com/cuviper/autocfg) | 1.5.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/autocfg-1.5.2/LICENSE-APACHE) |
| [av-scenechange](https://github.com/rust-av/av-scenechange) | 0.14.1 | MIT | [Texts](licenses/rust/av-scenechange-0.14.1/LICENSE) |
| [av1-grain](https://github.com/rust-av/av1-grain) | 0.2.5 | BSD-2-Clause | [Texts](licenses/rust/av1-grain-0.2.5/LICENSE) |
| [avif-serialize](https://github.com/kornelski/avif-serialize) | 0.8.9 | BSD-3-Clause | [Texts](licenses/rust/avif-serialize-0.8.9/LICENSE) |
| [aws-lc-rs](https://github.com/aws/aws-lc-rs) | 1.20.0 | ISC AND (Apache-2.0 OR ISC) | [Texts](licenses/rust/aws-lc-rs-1.20.0/LICENSE) |
| [aws-lc-sys](https://github.com/aws/aws-lc-rs) | 0.48.0 | ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0) | [Texts](licenses/rust/aws-lc-sys-0.48.0/LICENSE) |
| [backtrace](https://github.com/rust-lang/backtrace-rs) | 0.3.77 | MIT OR Apache-2.0 | [Texts](licenses/rust/backtrace-0.3.77/LICENSE-APACHE) |
| [base64](https://github.com/marshallpierce/rust-base64) | 0.23.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/base64-0.23.1/LICENSE-APACHE) |
| [basic-toml](https://github.com/dtolnay/basic-toml) | 0.1.10 | MIT OR Apache-2.0 | [Texts](licenses/rust/basic-toml-0.1.10/LICENSE-APACHE) |
| [bit-set](https://github.com/contain-rs/bit-set) | 0.10.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/bit-set-0.10.0/LICENSE-APACHE) |
| [bit-vec](https://github.com/contain-rs/bit-vec) | 0.9.1 | Apache-2.0 OR MIT | [Texts](licenses/rust/bit-vec-0.9.1/LICENSE-APACHE) |
| [bit_field](https://github.com/phil-opp/rust-bit-field) | 0.10.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/bit_field-0.10.4/LICENSE-APACHE) |
| [bitflags](https://github.com/bitflags/bitflags) | 1.3.2 | MIT/Apache-2.0 | [Texts](licenses/rust/bitflags-1.3.2/LICENSE-APACHE) |
| [bitflags](https://github.com/bitflags/bitflags) | 2.13.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/bitflags-2.13.2/LICENSE-APACHE) |
| [bitstream-io](https://github.com/tuffy/bitstream-io) | 4.10.0 | MIT/Apache-2.0 | [Texts](licenses/rust/bitstream-io-4.10.0/LICENSE-APACHE) |
| [block](http://github.com/SSheldon/rust-block) | 0.1.6 | MIT | [Texts](licenses/upstream/block-0.1.6/PACKAGE-NOTICE.txt) |
| [block-buffer](https://github.com/RustCrypto/utils) | 0.10.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/block-buffer-0.10.4/LICENSE-APACHE) |
| [block-buffer](https://github.com/RustCrypto/utils) | 0.12.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/block-buffer-0.12.3/LICENSE-APACHE) |
| [block-padding](https://github.com/RustCrypto/utils) | 0.3.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/block-padding-0.3.3/LICENSE-APACHE) |
| [block2](https://github.com/madsmtm/objc2) | 0.5.1 | MIT | [Texts](licenses/upstream/block2-0.5.1/LICENSE.txt) |
| [block2](https://github.com/madsmtm/objc2) | 0.6.2 | MIT | [Texts](licenses/upstream/block2-0.6.2/LICENSE.md) |
| [blocking](https://github.com/smol-rs/blocking) | 1.7.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/blocking-1.7.0/LICENSE-APACHE) |
| [built](https://github.com/lukaslueg/built) | 0.8.1 | MIT | [Texts](licenses/rust/built-0.8.1/LICENSE) |
| [bumpalo](https://github.com/fitzgen/bumpalo) | 3.20.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/bumpalo-3.20.4/LICENSE-APACHE) |
| [bytemuck](https://github.com/Lokathor/bytemuck) | 1.25.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/rust/bytemuck-1.25.2/LICENSE-APACHE) |
| [bytemuck_derive](https://github.com/Lokathor/bytemuck) | 1.12.1 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/rust/bytemuck_derive-1.12.1/LICENSE-APACHE) |
| [byteorder](https://github.com/BurntSushi/byteorder) | 1.5.1 | Unlicense OR MIT | [Texts](licenses/rust/byteorder-1.5.1/COPYING) |
| [byteorder-lite](https://github.com/image-rs/byteorder-lite) | 0.1.0 | Unlicense OR MIT | [Texts](licenses/rust/byteorder-lite-0.1.0/LICENSE-MIT) |
| [bytes](https://github.com/tokio-rs/bytes) | 1.12.2 | MIT | [Texts](licenses/rust/bytes-1.12.2/LICENSE) |
| [calloop](https://github.com/Smithay/calloop) | 0.14.5 | MIT | [Texts](licenses/rust/calloop-0.14.5/LICENSE.txt) |
| [calloop-wayland-source](https://github.com/smithay/calloop-wayland-source) | 0.4.2 | MIT | [Texts](licenses/rust/calloop-wayland-source-0.4.2/LICENSE.txt) |
| [camino](https://github.com/camino-rs/camino) | 1.2.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/camino-1.2.6/LICENSE-APACHE) |
| [cargo-platform](https://github.com/rust-lang/cargo) | 0.3.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/cargo-platform-0.3.3/LICENSE-APACHE) |
| [cargo_metadata](https://github.com/oli-obk/cargo_metadata) | 0.23.1 | MIT | [Texts](licenses/rust/cargo_metadata-0.23.1/LICENSE-MIT) |
| [cbc](https://github.com/RustCrypto/block-modes) | 0.1.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/cbc-0.1.2/LICENSE-APACHE) |
| [cbindgen](https://github.com/mozilla/cbindgen) | 0.28.0 | MPL-2.0 | [Texts](licenses/rust/cbindgen-0.28.0/LICENSE) |
| [cc](https://github.com/rust-lang/cc-rs) | 1.15.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/cc-1.15.0/LICENSE-APACHE) |
| [cfg-if](https://github.com/rust-lang/cfg-if) | 1.0.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/cfg-if-1.0.5/LICENSE-APACHE) |
| [cfg_aliases](https://github.com/katharostech/cfg_aliases) | 0.2.2 | MIT | [Texts](licenses/rust/cfg_aliases-0.2.2/LICENSE) |
| [chacha20](https://github.com/RustCrypto/stream-ciphers) | 0.10.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/chacha20-0.10.2/LICENSE-APACHE) |
| [cipher](https://github.com/RustCrypto/traits) | 0.4.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/cipher-0.4.4/LICENSE-APACHE) |
| [clap](https://github.com/clap-rs/clap) | 4.6.10 | MIT OR Apache-2.0 | [Texts](licenses/rust/clap-4.6.10/LICENSE-APACHE) |
| [clap_builder](https://github.com/clap-rs/clap) | 4.6.10 | MIT OR Apache-2.0 | [Texts](licenses/rust/clap_builder-4.6.10/LICENSE-APACHE) |
| [clap_derive](https://github.com/clap-rs/clap) | 4.6.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/clap_derive-4.6.9/LICENSE-APACHE) |
| [clap_lex](https://github.com/clap-rs/clap) | 1.1.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/clap_lex-1.1.2/LICENSE-APACHE) |
| [cmake](https://github.com/rust-lang/cmake-rs) | 0.1.58 | MIT OR Apache-2.0 | [Texts](licenses/rust/cmake-0.1.58/LICENSE-APACHE) |
| [cocoa](https://github.com/servo/core-foundation-rs) | 0.25.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/cocoa-0.25.0/COPYRIGHT) |
| [cocoa-foundation](https://github.com/servo/core-foundation-rs) | 0.1.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/cocoa-foundation-0.1.2/LICENSE-APACHE) |
| [codespan-reporting](https://github.com/brendanzab/codespan) | 0.13.1 | Apache-2.0 | [Texts](licenses/rust/codespan-reporting-0.13.1/LICENSE) |
| [color_quant](https://github.com/image-rs/color_quant.git) | 1.1.0 | MIT | [Texts](licenses/rust/color_quant-1.1.0/LICENSE) |
| [compression-codecs](https://github.com/Nullus157/async-compression) | 0.4.49 | MIT OR Apache-2.0 | [Texts](licenses/rust/compression-codecs-0.4.49/LICENSE-APACHE) |
| [compression-core](https://github.com/Nullus157/async-compression) | 0.4.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/compression-core-0.4.34/LICENSE-APACHE) |
| [concurrent-queue](https://github.com/smol-rs/concurrent-queue) | 2.5.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/concurrent-queue-2.5.0/LICENSE-APACHE) |
| [console_error_panic_hook](https://github.com/rustwasm/console_error_panic_hook) | 0.1.7 | Apache-2.0/MIT | [Texts](licenses/rust/console_error_panic_hook-0.1.7/LICENSE-APACHE) |
| [const-oid](https://github.com/RustCrypto/formats) | 0.10.3 | Apache-2.0 OR MIT | [Texts](licenses/rust/const-oid-0.10.3/LICENSE-APACHE) |
| [const-random](https://github.com/tkaitchuck/constrandom) | 0.1.20 | MIT OR Apache-2.0 | [Texts](licenses/rust/const-random-0.1.20/LICENSE-APACHE) |
| [const-random-macro](https://github.com/tkaitchuck/constrandom) | 0.1.18 | MIT OR Apache-2.0 | [Texts](licenses/rust/const-random-macro-0.1.18/LICENSE-APACHE) |
| [constant_time_eq](https://codeberg.org/cesarb/constant_time_eq) | 0.6.2 | CC0-1.0 OR MIT-0 OR Apache-2.0 | [Texts](licenses/rust/constant_time_eq-0.6.2/LICENSE-APACHE) |
| [convert_case](https://github.com/rutrum/convert-case) | 0.10.0 | MIT | [Texts](licenses/rust/convert_case-0.10.0/LICENSE) |
| [core-foundation](https://github.com/servo/core-foundation-rs) | 0.10.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-foundation-0.10.1/LICENSE-APACHE) |
| [core-foundation](https://github.com/servo/core-foundation-rs) | 0.9.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-foundation-0.9.4/LICENSE-APACHE) |
| [core-foundation-sys](https://github.com/servo/core-foundation-rs) | 0.8.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-foundation-sys-0.8.7/LICENSE-APACHE) |
| [core-graphics](https://github.com/servo/core-foundation-rs) | 0.23.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-graphics-0.23.2/COPYRIGHT) |
| [core-graphics](https://github.com/servo/core-foundation-rs) | 0.24.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-graphics-0.24.0/COPYRIGHT) |
| [core-graphics-helmer-fork](https://github.com/servo/core-foundation-rs) | 0.24.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-graphics-helmer-fork-0.24.0/COPYRIGHT) |
| [core-graphics-types](https://github.com/servo/core-foundation-rs) | 0.1.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-graphics-types-0.1.3/LICENSE-APACHE) |
| [core-graphics-types](https://github.com/servo/core-foundation-rs) | 0.2.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-graphics-types-0.2.0/LICENSE-APACHE) |
| [core-text](https://github.com/servo/core-foundation-rs) | 21.0.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/core-text-21.0.0/COPYRIGHT) |
| [core_detect](https://github.com/thomcc/core_detect) | 1.0.0 | MIT/Apache-2.0 | [Texts](licenses/rust/core_detect-1.0.0/LICENSE-APACHE) |
| [core_maths](https://github.com/robertbastian/core_maths) | 0.1.1 | MIT | [Texts](licenses/rust/core_maths-0.1.1/LICENSE) |
| [cosmic-text](https://github.com/pop-os/cosmic-text) | 0.19.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/cosmic-text-0.19.0/LICENSE-APACHE) |
| [cpufeatures](https://github.com/RustCrypto/utils) | 0.2.17 | MIT OR Apache-2.0 | [Texts](licenses/rust/cpufeatures-0.2.17/LICENSE-APACHE) |
| [cpufeatures](https://github.com/RustCrypto/utils) | 0.3.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/cpufeatures-0.3.2/LICENSE-APACHE) |
| [crc32fast](https://github.com/srijs/rust-crc32fast) | 1.5.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/crc32fast-1.5.6/LICENSE-APACHE) |
| [crossbeam-channel](https://github.com/crossbeam-rs/crossbeam) | 0.5.17 | MIT OR Apache-2.0 | [Texts](licenses/rust/crossbeam-channel-0.5.17/LICENSE-APACHE) |
| [crossbeam-deque](https://github.com/crossbeam-rs/crossbeam) | 0.8.8 | MIT OR Apache-2.0 | [Texts](licenses/rust/crossbeam-deque-0.8.8/LICENSE-APACHE) |
| [crossbeam-epoch](https://github.com/crossbeam-rs/crossbeam) | 0.9.21 | MIT OR Apache-2.0 | [Texts](licenses/rust/crossbeam-epoch-0.9.21/LICENSE-APACHE) |
| [crossbeam-utils](https://github.com/crossbeam-rs/crossbeam) | 0.8.23 | MIT OR Apache-2.0 | [Texts](licenses/rust/crossbeam-utils-0.8.23/LICENSE-APACHE) |
| [crunchy](https://github.com/eira-fransham/crunchy) | 0.2.4 | MIT | [Texts](licenses/rust/crunchy-0.2.4/LICENSE) |
| [crypto-common](https://github.com/RustCrypto/traits) | 0.1.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/crypto-common-0.1.7/LICENSE-APACHE) |
| [crypto-common](https://github.com/RustCrypto/traits) | 0.2.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/crypto-common-0.2.2/LICENSE-APACHE) |
| [ctor](https://github.com/mmastrac/linktime) | 1.0.15 | Apache-2.0 OR MIT | [Texts](licenses/rust/ctor-1.0.15/LICENSE-APACHE) |
| [data-encoding](https://github.com/ia0/data-encoding) | 2.11.1 | MIT | [Texts](licenses/rust/data-encoding-2.11.1/LICENSE) |
| [data-url](https://github.com/servo/rust-url) | 0.3.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/data-url-0.3.2/LICENSE-APACHE) |
| [deranged](https://github.com/jhpratt/deranged) | 0.5.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/deranged-0.5.9/LICENSE-Apache) |
| [derive_more](https://github.com/JelteF/derive_more) | 2.1.1 | MIT | [Texts](licenses/rust/derive_more-2.1.1/LICENSE) |
| [derive_more-impl](https://github.com/JelteF/derive_more) | 2.1.1 | MIT | [Texts](licenses/rust/derive_more-impl-2.1.1/LICENSE) |
| [digest](https://github.com/RustCrypto/traits) | 0.10.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/digest-0.10.7/LICENSE-APACHE) |
| [digest](https://github.com/RustCrypto/traits) | 0.11.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/digest-0.11.3/LICENSE-APACHE) |
| [directories](https://github.com/soc/directories-rs) | 6.0.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/directories-6.0.0/LICENSE-APACHE) |
| [dirs](https://github.com/soc/dirs-rs) | 5.0.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/dirs-5.0.1/LICENSE-APACHE) |
| [dirs-sys](https://github.com/dirs-dev/dirs-sys-rs) | 0.4.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/dirs-sys-0.4.1/LICENSE-APACHE) |
| [dirs-sys](https://github.com/dirs-dev/dirs-sys-rs) | 0.5.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/dirs-sys-0.5.0/LICENSE-APACHE) |
| [dispatch](http://github.com/SSheldon/rust-dispatch) | 0.2.0 | MIT | [Texts](licenses/upstream/dispatch-0.2.0/PACKAGE-NOTICE.txt) |
| [dispatch2](https://github.com/madsmtm/objc2) | 0.3.1 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/dispatch2-0.3.1/LICENSE.md) |
| [displaydoc](https://github.com/yaahc/displaydoc) | 0.2.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/displaydoc-0.2.7/LICENSE-APACHE) |
| [dlib](https://github.com/elinorbgr/dlib) | 0.5.3 | MIT | [Texts](licenses/rust/dlib-0.5.3/LICENSE.txt) |
| [document-features](https://github.com/slint-ui/document-features) | 0.2.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/document-features-0.2.12/LICENSE-APACHE) |
| [downcast-rs](https://github.com/marcianx/downcast-rs) | 1.2.1 | MIT/Apache-2.0 | [Texts](licenses/rust/downcast-rs-1.2.1/LICENSE-APACHE) |
| [dunce](https://gitlab.com/kornelski/dunce) | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 | [Texts](licenses/rust/dunce-1.0.5/LICENSE) |
| [dwrote](https://github.com/servo/dwrote-rs) | 0.11.5 | MPL-2.0 | [Texts](licenses/upstream/dwrote-0.11.5/PACKAGE-NOTICE.txt) |
| [dyn-clone](https://github.com/dtolnay/dyn-clone) | 1.0.20 | MIT OR Apache-2.0 | [Texts](licenses/rust/dyn-clone-1.0.20/LICENSE-APACHE) |
| [either](https://github.com/rayon-rs/either) | 1.19.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/either-1.19.0/LICENSE-APACHE) |
| [embed-resource](https://github.com/nabijaczleweli/rust-embed-resource) | 3.0.12 | MIT | [Texts](licenses/rust/embed-resource-3.0.12/LICENSE) |
| [encoding_rs](https://github.com/hsivonen/encoding_rs) | 0.8.44 | (Apache-2.0 OR MIT) AND BSD-3-Clause | [Texts](licenses/rust/encoding_rs-0.8.44/COPYRIGHT) |
| [endi](https://github.com/zeenix/endi) | 1.1.1 | MIT | [Texts](licenses/rust/endi-1.1.1/LICENSE-MIT) |
| [enumflags2](https://github.com/meithecatte/enumflags2) | 0.7.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/enumflags2-0.7.12/LICENSE-APACHE) |
| [enumflags2_derive](https://github.com/meithecatte/enumflags2) | 0.7.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/enumflags2_derive-0.7.12/LICENSE-APACHE) |
| [enumn](https://github.com/dtolnay/enumn) | 0.1.14 | MIT OR Apache-2.0 | [Texts](licenses/rust/enumn-0.1.14/LICENSE-APACHE) |
| [equator](https://github.com/sarah-ek/equator/) | 0.4.2 | MIT | [Texts](licenses/rust/equator-0.4.2/LICENSE) |
| [equator-macro](https://github.com/sarah-ek/equator/) | 0.4.2 | MIT | [Texts](licenses/rust/equator-macro-0.4.2/LICENSE) |
| [equivalent](https://github.com/indexmap-rs/equivalent) | 1.0.3 | Apache-2.0 OR MIT | [Texts](licenses/rust/equivalent-1.0.3/LICENSE-APACHE) |
| [errno](https://github.com/lambda-fairy/rust-errno) | 0.3.15 | MIT OR Apache-2.0 | [Texts](licenses/rust/errno-0.3.15/LICENSE-APACHE) |
| [etagere](https://github.com/nical/etagere) | 0.2.15 | MIT/Apache-2.0 | [Texts](licenses/rust/etagere-0.2.15/LICENSE-APACHE) |
| [euclid](https://github.com/servo/euclid) | 0.22.14 | MIT OR Apache-2.0 | [Texts](licenses/rust/euclid-0.22.14/COPYRIGHT) |
| [event-listener](https://github.com/smol-rs/event-listener) | 5.4.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/event-listener-5.4.2/LICENSE-APACHE) |
| [event-listener-strategy](https://github.com/smol-rs/event-listener-strategy) | 0.5.4 | Apache-2.0 OR MIT | [Texts](licenses/rust/event-listener-strategy-0.5.4/LICENSE-APACHE) |
| [exr](https://github.com/johannesvollmer/exrs) | 1.74.3 | BSD-3-Clause | [Texts](licenses/rust/exr-1.74.3/LICENSE.md) |
| [fallible-iterator](https://github.com/sfackler/rust-fallible-iterator) | 0.3.0 | MIT/Apache-2.0 | [Texts](licenses/rust/fallible-iterator-0.3.0/LICENSE-APACHE) |
| [fallible-streaming-iterator](https://github.com/sfackler/fallible-streaming-iterator) | 0.1.9 | MIT/Apache-2.0 | [Texts](licenses/rust/fallible-streaming-iterator-0.1.9/LICENSE-APACHE) |
| [fastrand](https://github.com/smol-rs/fastrand) | 2.5.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/fastrand-2.5.0/LICENSE-APACHE) |
| [fax](https://github.com/pdf-rs/fax) | 0.2.7 | MIT | [Texts](licenses/rust/fax-0.2.7/LICENSE) |
| [fdeflate](https://github.com/image-rs/fdeflate) | 0.3.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/fdeflate-0.3.7/LICENSE-APACHE) |
| [filedescriptor](https://github.com/wezterm/wezterm) | 0.8.3 | MIT | [Texts](licenses/rust/filedescriptor-0.8.3/LICENSE.md) |
| [find-msvc-tools](https://github.com/rust-lang/cc-rs) | 0.1.18 | MIT OR Apache-2.0 | [Texts](licenses/rust/find-msvc-tools-0.1.18/LICENSE-APACHE) |
| [flate2](https://github.com/rust-lang/flate2-rs) | 1.1.11 | MIT OR Apache-2.0 | [Texts](licenses/rust/flate2-1.1.11/LICENSE-APACHE) |
| [float-cmp](https://github.com/mikedilger/float-cmp) | 0.9.0 | MIT | [Texts](licenses/rust/float-cmp-0.9.0/LICENSE) |
| [float-ord](https://github.com/notriddle/rust-float-ord) | 0.3.2 | MIT / Apache-2.0 | [Texts](licenses/rust/float-ord-0.3.2/LICENSE-APACHE) |
| [flume](https://github.com/zesterer/flume) | 0.12.0 | Apache-2.0/MIT | [Texts](licenses/rust/flume-0.12.0/LICENSE-APACHE) |
| [foldhash](https://github.com/orlp/foldhash) | 0.2.0 | Zlib | [Texts](licenses/rust/foldhash-0.2.0/LICENSE) |
| [font-types](https://github.com/googlefonts/fontations) | 0.11.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/font-types-0.11.3/LICENSE-APACHE) |
| [font-types](https://github.com/googlefonts/fontations) | 0.12.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/font-types-0.12.7/LICENSE-APACHE) |
| [fontconfig-parser](https://github.com/Riey/fontconfig-parser) | 0.5.9 | MIT | [Texts](licenses/rust/fontconfig-parser-0.5.9/LICENSE) |
| [fontdb](https://github.com/RazrFalcon/fontdb) | 0.23.0 | MIT | [Texts](licenses/rust/fontdb-0.23.0/LICENSE) |
| [fontdb](https://github.com/RazrFalcon/fontdb) | 0.24.0 | MIT | [Texts](licenses/rust/fontdb-0.24.0/LICENSE) |
| [foreign-types](https://github.com/sfackler/foreign-types) | 0.5.0 | MIT/Apache-2.0 | [Texts](licenses/rust/foreign-types-0.5.0/LICENSE-APACHE) |
| [foreign-types-macros](https://github.com/sfackler/foreign-types) | 0.2.4 | MIT/Apache-2.0 | [Texts](licenses/rust/foreign-types-macros-0.2.4/LICENSE-APACHE) |
| [foreign-types-shared](https://github.com/sfackler/foreign-types) | 0.3.1 | MIT/Apache-2.0 | [Texts](licenses/rust/foreign-types-shared-0.3.1/LICENSE-APACHE) |
| [form_urlencoded](https://github.com/servo/rust-url) | 1.2.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/form_urlencoded-1.2.3/LICENSE-APACHE) |
| [freetype-sys](https://github.com/PistonDevelopers/freetype-sys.git) | 0.20.1 | MIT | [Texts](licenses/rust/freetype-sys-0.20.1/LICENSE) |
| [fs-err](https://github.com/andrewhickman/fs-err) | 3.3.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/fs-err-3.3.2/LICENSE-APACHE) |
| [futures](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-0.3.34/LICENSE-APACHE) |
| [futures-channel](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-channel-0.3.34/LICENSE-APACHE) |
| [futures-core](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-core-0.3.34/LICENSE-APACHE) |
| [futures-executor](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-executor-0.3.34/LICENSE-APACHE) |
| [futures-io](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-io-0.3.34/LICENSE-APACHE) |
| [futures-lite](https://github.com/smol-rs/futures-lite) | 2.7.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/futures-lite-2.7.0/LICENSE-APACHE) |
| [futures-macro](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-macro-0.3.34/LICENSE-APACHE) |
| [futures-sink](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-sink-0.3.34/LICENSE-APACHE) |
| [futures-task](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-task-0.3.34/LICENSE-APACHE) |
| [futures-util](https://github.com/rust-lang/futures-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/futures-util-0.3.34/LICENSE-APACHE) |
| [generic-array](https://github.com/fizyk20/generic-array.git) | 0.14.7 | MIT | [Texts](licenses/rust/generic-array-0.14.7/LICENSE) |
| [gethostname](https://codeberg.org/swsnr/gethostname.rs.git) | 1.1.0 | Apache-2.0 | [Texts](licenses/rust/gethostname-1.1.0/LICENSE) |
| [getrandom](https://github.com/rust-random/getrandom) | 0.2.17 | MIT OR Apache-2.0 | [Texts](licenses/rust/getrandom-0.2.17/LICENSE-APACHE) |
| [getrandom](https://github.com/rust-random/getrandom) | 0.3.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/getrandom-0.3.4/LICENSE-APACHE) |
| [getrandom](https://github.com/rust-random/getrandom) | 0.4.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/getrandom-0.4.4/LICENSE-APACHE) |
| [gif](https://github.com/image-rs/image-gif) | 0.14.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/gif-0.14.2/LICENSE-APACHE) |
| [gimli](https://github.com/gimli-rs/gimli) | 0.34.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/gimli-0.34.1/LICENSE-APACHE) |
| [gl_generator](https://github.com/brendanzab/gl-rs/) | 0.14.0 | Apache-2.0 | [Texts](licenses/upstream/gl_generator-0.14.0/LICENSE) |
| [glob](https://github.com/rust-lang/glob) | 0.3.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/glob-0.3.4/LICENSE-APACHE) |
| [glow](https://github.com/grovesNL/glow) | 0.17.0 | MIT OR Apache-2.0 OR Zlib | [Texts](licenses/rust/glow-0.17.0/LICENSE-APACHE) |
| [glutin_wgl_sys](https://github.com/rust-windowing/glutin) | 0.6.1 | Apache-2.0 | [Texts](licenses/rust/glutin_wgl_sys-0.6.1/LICENSE) |
| [goblin](https://github.com/m4b/goblin) | 0.8.2 | MIT | [Texts](licenses/rust/goblin-0.8.2/LICENSE) |
| [gpu-allocator](https://github.com/Traverse-Research/gpu-allocator) | 0.28.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/gpu-allocator-0.28.0/LICENSE-APACHE) |
| [gpui-pre](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-0.3.16/LICENSE-APACHE) |
| [gpui-pre-apple](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-apple-0.3.16/LICENSE-APACHE) |
| [gpui-pre-d3d11](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-d3d11-0.3.16/LICENSE-APACHE) |
| [gpui-pre-derive-refineable](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-derive-refineable-0.3.16/LICENSE-APACHE) |
| [gpui-pre-http-client](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-http-client-0.3.16/LICENSE-APACHE) |
| [gpui-pre-ios](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-ios-0.3.16/LICENSE-APACHE) |
| [gpui-pre-linux](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-linux-0.3.16/LICENSE-APACHE) |
| [gpui-pre-macos](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-macos-0.3.16/LICENSE-APACHE) |
| [gpui-pre-macros](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-macros-0.3.16/LICENSE-APACHE) |
| [gpui-pre-platform](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-platform-0.3.16/LICENSE-APACHE) |
| [gpui-pre-refineable](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-refineable-0.3.16/LICENSE-APACHE) |
| [gpui-pre-scheduler](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-scheduler-0.3.16/LICENSE-APACHE) |
| [gpui-pre-shared-string](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-shared-string-0.3.16/LICENSE-APACHE) |
| [gpui-pre-sum-tree](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-sum-tree-0.3.16/LICENSE-APACHE) |
| [gpui-pre-util](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-util-0.3.16/LICENSE-APACHE) |
| [gpui-pre-web](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-web-0.3.16/LICENSE-APACHE) |
| [gpui-pre-wgpu](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-wgpu-0.3.16/LICENSE-APACHE) |
| [gpui-pre-windows](https://github.com/zed-industries/zed) | 0.3.16 | Apache-2.0 | [Texts](licenses/rust/gpui-pre-windows-0.3.16/LICENSE-APACHE) |
| [half](https://github.com/VoidStarKat/half-rs) | 2.7.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/half-2.7.1/LICENSE-APACHE) |
| [harfrust](https://github.com/harfbuzz/harfrust) | 0.12.0 | MIT | [Texts](licenses/rust/harfrust-0.12.0/LICENSE) |
| [harfrust](https://github.com/harfbuzz/harfrust) | 0.5.2 | MIT | [Texts](licenses/upstream/harfrust-0.5.2/LICENSE) |
| [hash32](https://github.com/japaric/hash32) | 0.3.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/hash32-0.3.1/LICENSE-APACHE) |
| [hashbrown](https://github.com/rust-lang/hashbrown) | 0.14.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/hashbrown-0.14.5/LICENSE-APACHE) |
| [hashbrown](https://github.com/rust-lang/hashbrown) | 0.16.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/hashbrown-0.16.1/LICENSE-APACHE) |
| [hashbrown](https://github.com/rust-lang/hashbrown) | 0.17.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/hashbrown-0.17.2/LICENSE-APACHE) |
| [hashlink](https://github.com/djc/hashlink) | 0.12.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/hashlink-0.12.3/LICENSE-APACHE) |
| [heapless](https://github.com/rust-embedded/heapless) | 0.9.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/heapless-0.9.4/LICENSE-APACHE) |
| [heck](https://github.com/withoutboats/heck) | 0.4.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/heck-0.4.1/LICENSE-APACHE) |
| [heck](https://github.com/withoutboats/heck) | 0.5.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/heck-0.5.0/LICENSE-APACHE) |
| [hermit-abi](https://github.com/hermit-os/hermit-rs) | 0.5.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/hermit-abi-0.5.3/LICENSE-APACHE) |
| [hex](https://github.com/KokaKiwi/rust-hex) | 0.4.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/hex-0.4.3/LICENSE-APACHE) |
| [hkdf](https://github.com/RustCrypto/KDFs/) | 0.12.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/hkdf-0.12.4/LICENSE-APACHE) |
| [hmac](https://github.com/RustCrypto/MACs) | 0.12.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/hmac-0.12.1/LICENSE-APACHE) |
| [http](https://github.com/hyperium/http) | 1.6.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/http-1.6.0/LICENSE-APACHE) |
| [http-body](https://github.com/hyperium/http-body) | 1.1.0 | MIT | [Texts](licenses/rust/http-body-1.1.0/LICENSE) |
| [http-body-util](https://github.com/hyperium/http-body) | 0.1.5 | MIT | [Texts](licenses/rust/http-body-util-0.1.5/LICENSE) |
| [httparse](https://github.com/seanmonstar/httparse) | 1.10.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/httparse-1.10.1/LICENSE-APACHE) |
| [hybrid-array](https://github.com/RustCrypto/hybrid-array) | 0.4.16 | MIT OR Apache-2.0 | [Texts](licenses/rust/hybrid-array-0.4.16/LICENSE-APACHE) |
| [hyper](https://github.com/hyperium/hyper) | 1.13.1 | MIT | [Texts](licenses/rust/hyper-1.13.1/LICENSE) |
| [hyper-rustls](https://github.com/rustls/hyper-rustls) | 0.27.11 | Apache-2.0 OR ISC OR MIT | [Texts](licenses/rust/hyper-rustls-0.27.11/LICENSE-APACHE) |
| [hyper-util](https://github.com/hyperium/hyper-util) | 0.1.22 | MIT | [Texts](licenses/rust/hyper-util-0.1.22/LICENSE) |
| [icu_collections](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_collections-2.4.0/LICENSE) |
| [icu_locale_core](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_locale_core-2.4.0/LICENSE) |
| [icu_locale_fallback](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_locale_fallback-2.4.0/LICENSE) |
| [icu_locale_fallback_data](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_locale_fallback_data-2.4.0/LICENSE) |
| [icu_normalizer](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_normalizer-2.4.0/LICENSE) |
| [icu_normalizer_data](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_normalizer_data-2.4.0/LICENSE) |
| [icu_properties](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_properties-2.4.0/LICENSE) |
| [icu_properties_data](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_properties_data-2.4.0/LICENSE) |
| [icu_provider](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_provider-2.4.0/LICENSE) |
| [icu_segmenter](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_segmenter-2.4.0/LICENSE) |
| [icu_segmenter_data](https://github.com/unicode-org/icu4x) | 2.4.0 | Unicode-3.0 | [Texts](licenses/rust/icu_segmenter_data-2.4.0/LICENSE) |
| [idna](https://github.com/servo/rust-url/) | 1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/idna-1.1.0/LICENSE-APACHE) |
| [idna_adapter](https://github.com/hsivonen/idna_adapter) | 1.2.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/idna_adapter-1.2.2/LICENSE-APACHE) |
| [image](https://github.com/image-rs/image) | 0.25.10 | MIT OR Apache-2.0 | [Texts](licenses/rust/image-0.25.10/LICENSE-APACHE) |
| [image-webp](https://github.com/image-rs/image-webp) | 0.2.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/image-webp-0.2.5/LICENSE-APACHE) |
| [imagesize](https://github.com/Roughsketch/imagesize) | 0.15.0 | MIT | [Texts](licenses/rust/imagesize-0.15.0/LICENSE) |
| [imgref](https://github.com/kornelski/imgref) | 1.12.3 | CC0-1.0 OR Apache-2.0 | [Texts](licenses/rust/imgref-1.12.3/LICENSE-APACHE) |
| [indexmap](https://github.com/indexmap-rs/indexmap) | 2.15.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/indexmap-2.15.0/LICENSE-APACHE) |
| [inout](https://github.com/RustCrypto/utils) | 0.1.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/inout-0.1.4/LICENSE-APACHE) |
| [interpolate_name](https://github.com/lu-zero/interpolate_name) | 0.2.4 | MIT | [Texts](licenses/rust/interpolate_name-0.2.4/LICENSE) |
| [inventory](https://github.com/dtolnay/inventory) | 0.3.27 | MIT OR Apache-2.0 | [Texts](licenses/rust/inventory-0.3.27/LICENSE-APACHE) |
| [ipnet](https://github.com/krisprice/ipnet) | 2.12.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/ipnet-2.12.3/LICENSE-APACHE) |
| [is-docker](https://github.com/TheLarkInn/is-docker) | 0.2.0 | MIT | [Texts](licenses/rust/is-docker-0.2.0/LICENSE) |
| [is-wsl](https://github.com/TheLarkInn/is-wsl) | 0.4.0 | MIT | [Texts](licenses/rust/is-wsl-0.4.0/LICENSE) |
| [itertools](https://github.com/rust-itertools/itertools) | 0.14.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/itertools-0.14.0/LICENSE-APACHE) |
| [itoa](https://github.com/dtolnay/itoa) | 1.0.19 | MIT OR Apache-2.0 | [Texts](licenses/rust/itoa-1.0.19/LICENSE-APACHE) |
| [jiff](https://github.com/BurntSushi/jiff) | 0.2.46 | Unlicense OR MIT | [Texts](licenses/rust/jiff-0.2.46/COPYING) |
| [jiff](https://github.com/BurntSushi/jiff) | 1.1.1 | Unlicense OR MIT | [Texts](licenses/rust/jiff-1.1.1/COPYING) |
| [jiff-core](https://github.com/BurntSushi/jiff) | 0.1.8 | Unlicense OR MIT | [Texts](licenses/rust/jiff-core-0.1.8/COPYING) |
| [jiff-core](https://github.com/BurntSushi/jiff) | 1.1.1 | Unlicense OR MIT | [Texts](licenses/rust/jiff-core-1.1.1/COPYING) |
| [jiff-static](https://github.com/BurntSushi/jiff) | 0.2.46 | Unlicense OR MIT | [Texts](licenses/rust/jiff-static-0.2.46/COPYING) |
| [jiff-static](https://github.com/BurntSushi/jiff) | 1.1.1 | Unlicense OR MIT | [Texts](licenses/rust/jiff-static-1.1.1/COPYING) |
| [jiff-tzdb](https://github.com/BurntSushi/jiff) | 0.1.10 | Unlicense OR MIT | [Texts](licenses/rust/jiff-tzdb-0.1.10/COPYING) |
| [jiff-tzdb](https://github.com/BurntSushi/jiff) | 1.0.0 | Unlicense OR MIT | [Texts](licenses/rust/jiff-tzdb-1.0.0/COPYING) |
| [jiff-tzdb-platform](https://github.com/BurntSushi/jiff) | 0.1.3 | Unlicense OR MIT | [Texts](licenses/rust/jiff-tzdb-platform-0.1.3/COPYING) |
| [jiff-tzdb-platform](https://github.com/BurntSushi/jiff) | 1.0.0 | Unlicense OR MIT | [Texts](licenses/rust/jiff-tzdb-platform-1.0.0/COPYING) |
| [jni](https://github.com/jni-rs/jni-rs) | 0.22.5 | MIT OR Apache-2.0 | [Texts](licenses/upstream/jni-0.22.5/LICENSE-APACHE) |
| [jni-macros](https://github.com/jni-rs/jni-rs) | 0.22.5 | MIT OR Apache-2.0 | [Texts](licenses/upstream/jni-macros-0.22.5/LICENSE-APACHE) |
| [jni-sys](https://github.com/jni-rs/jni-sys) | 0.3.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/jni-sys-0.3.1/LICENSE-APACHE) |
| [jni-sys](https://github.com/jni-rs/jni-sys) | 0.4.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/jni-sys-0.4.1/LICENSE-APACHE) |
| [jni-sys-macros](https://github.com/jni-rs/jni-sys) | 0.4.1 | MIT OR Apache-2.0 | [Texts](licenses/upstream/jni-sys-macros-0.4.1/LICENSE-APACHE) |
| [jobserver](https://github.com/rust-lang/jobserver-rs) | 0.1.36 | MIT OR Apache-2.0 | [Texts](licenses/rust/jobserver-0.1.36/LICENSE-APACHE) |
| [js-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys) | 0.3.107 | MIT OR Apache-2.0 | [Texts](licenses/rust/js-sys-0.3.107/LICENSE-APACHE) |
| [khronos-egl](https://github.com/timothee-haudebourg/khronos-egl) | 6.0.0 | MIT/Apache-2.0 | [Texts](licenses/rust/khronos-egl-6.0.0/LICENSE-APACHE) |
| [khronos_api](https://github.com/brendanzab/gl-rs/) | 3.1.0 | Apache-2.0 | [Texts](licenses/upstream/khronos_api-3.1.0/LICENSE) |
| [kurbo](https://github.com/linebender/kurbo) | 0.13.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/kurbo-0.13.2/LICENSE-APACHE) |
| [lazy_static](https://github.com/rust-lang-nursery/lazy-static.rs) | 1.5.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/lazy_static-1.5.1/LICENSE-APACHE) |
| [lebe](https://github.com/johannesvollmer/lebe) | 0.5.3 | BSD-3-Clause | [Texts](licenses/rust/lebe-0.5.3/LICENSE-BSD-3-Clause) |
| [libc](https://github.com/rust-lang/libc) | 0.2.192 | MIT OR Apache-2.0 | [Texts](licenses/rust/libc-0.2.192/LICENSE-APACHE) |
| [libfuzzer-sys](https://github.com/rust-fuzz/libfuzzer) | 0.4.13 | (MIT OR Apache-2.0) AND NCSA | [Texts](licenses/rust/libfuzzer-sys-0.4.13/LICENSE-APACHE) |
| [libloading](https://github.com/nagisa/rust_libloading/) | 0.8.9 | ISC | [Texts](licenses/rust/libloading-0.8.9/LICENSE) |
| [libloading](https://github.com/nagisa/rust_libloading/) | 0.9.1 | ISC | [Texts](licenses/rust/libloading-0.9.1/LICENSE) |
| [libm](https://github.com/rust-lang/compiler-builtins) | 0.2.16 | MIT | [Texts](licenses/rust/libm-0.2.16/LICENSE.txt) |
| [libredox](https://gitlab.redox-os.org/redox-os/libredox.git) | 0.1.25 | MIT | [Texts](licenses/rust/libredox-0.1.25/LICENSE) |
| [libsqlite3-sys](https://github.com/rusqlite/rusqlite) | 0.41.0 | MIT | [Texts](licenses/rust/libsqlite3-sys-0.41.0/LICENSE) |
| [linebender_resource_handle](https://github.com/linebender/raw_resource_handle) | 0.1.1 | Apache-2.0 OR MIT | [Texts](licenses/rust/linebender_resource_handle-0.1.1/AUTHORS) |
| [link-section](https://github.com/mmastrac/linktime) | 0.19.5 | Apache-2.0 OR MIT | [Texts](licenses/rust/link-section-0.19.5/LICENSE-APACHE) |
| [linktime-proc-macro](https://github.com/mmastrac/linktime) | 0.2.3 | Apache-2.0 OR MIT | [Texts](licenses/rust/linktime-proc-macro-0.2.3/LICENSE-APACHE) |
| [linux-raw-sys](https://github.com/sunfishcode/linux-raw-sys) | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | [Texts](licenses/rust/linux-raw-sys-0.12.1/COPYRIGHT) |
| [litemap](https://github.com/unicode-org/icu4x) | 0.8.3 | Unicode-3.0 | [Texts](licenses/rust/litemap-0.8.3/LICENSE) |
| [litrs](https://github.com/LukasKalbertodt/litrs) | 1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/litrs-1.1.0/LICENSE-APACHE) |
| [lock_api](https://github.com/Amanieu/parking_lot) | 0.4.14 | MIT OR Apache-2.0 | [Texts](licenses/rust/lock_api-0.4.14/LICENSE-APACHE) |
| [log](https://github.com/rust-lang/log) | 0.4.35 | MIT OR Apache-2.0 | [Texts](licenses/rust/log-0.4.35/LICENSE-APACHE) |
| [loop9](https://gitlab.com/kornelski/loop9.git) | 0.1.5 | MIT | [Texts](licenses/rust/loop9-0.1.5/LICENSE) |
| [lru-slab](https://github.com/Ralith/lru-slab) | 0.1.3 | MIT OR Apache-2.0 OR Zlib | [Texts](licenses/rust/lru-slab-0.1.3/LICENSE-APACHE) |
| [lyon_geom](https://github.com/nical/lyon) | 1.0.20 | MIT OR Apache-2.0 | [Texts](licenses/upstream/lyon_geom-1.0.20/LICENSE-APACHE) |
| [lyon_path](https://github.com/nical/lyon) | 1.0.19 | MIT OR Apache-2.0 | [Texts](licenses/upstream/lyon_path-1.0.19/LICENSE-APACHE) |
| [mac-notification-sys](https://github.com/h4llow3En/mac-notification-sys) | 0.6.16 | MIT/Apache-2.0 | [Texts](licenses/upstream/mac-notification-sys-0.6.16/LICENSE-Apache) |
| [mach2](https://github.com/JohnTitor/mach2) | 0.6.0 | BSD-2-Clause OR MIT OR Apache-2.0 | [Texts](licenses/rust/mach2-0.6.0/LICENSE-APACHE) |
| [malloc_buf](https://github.com/SSheldon/malloc_buf) | 0.0.6 | MIT | [Texts](licenses/upstream/malloc_buf-0.0.6/PACKAGE-NOTICE.txt) |
| [maybe-rayon](https://github.com/shssoichiro/maybe-rayon) | 0.1.1 | MIT | [Texts](licenses/rust/maybe-rayon-0.1.1/LICENSE) |
| [md-5](https://github.com/RustCrypto/hashes) | 0.10.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/md-5-0.10.6/LICENSE-APACHE) |
| [memchr](https://github.com/BurntSushi/memchr) | 2.8.4 | Unlicense OR MIT | [Texts](licenses/rust/memchr-2.8.4/COPYING) |
| [memmap2](https://github.com/RazrFalcon/memmap2-rs) | 0.9.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/memmap2-0.9.12/LICENSE-APACHE) |
| [memoffset](https://github.com/Gilnaa/memoffset) | 0.9.1 | MIT | [Texts](licenses/rust/memoffset-0.9.1/LICENSE) |
| [minimal-lexical](https://github.com/Alexhuszagh/minimal-lexical) | 0.2.1 | MIT/Apache-2.0 | [Texts](licenses/rust/minimal-lexical-0.2.1/LICENSE-APACHE) |
| [miniz_oxide](https://github.com/Frommi/miniz_oxide/tree/master/miniz_oxide) | 0.8.9 | MIT OR Zlib OR Apache-2.0 | [Texts](licenses/rust/miniz_oxide-0.8.9/LICENSE) |
| [miniz_oxide](https://github.com/Frommi/miniz_oxide/tree/master/miniz_oxide) | 0.9.1 | MIT OR Zlib OR Apache-2.0 | [Texts](licenses/rust/miniz_oxide-0.9.1/LICENSE) |
| [mio](https://github.com/tokio-rs/mio) | 1.2.6 | MIT | [Texts](licenses/rust/mio-1.2.6/LICENSE) |
| [moka](https://github.com/moka-rs/moka) | 0.12.16 | (MIT OR Apache-2.0) AND Apache-2.0 | [Texts](licenses/rust/moka-0.12.16/LICENSE-APACHE) |
| [moxcms](https://github.com/awxkee/moxcms.git) | 0.8.2 | BSD-3-Clause OR Apache-2.0 | [Texts](licenses/rust/moxcms-0.8.2/LICENSE-APACHE.md) |
| [multiversion](https://github.com/calebzulawski/multiversion) | 0.8.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/multiversion-0.8.1/LICENSE-APACHE) |
| [multiversion-macros](https://github.com/calebzulawski/multiversion) | 0.8.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/multiversion-macros-0.8.1/LICENSE-APACHE) |
| [multiversion_no_op](https://github.com/hsivonen/multiversion_no_op) | 1.0.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/multiversion_no_op-1.0.0/COPYRIGHT) |
| [naga](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/naga-30.0.2/LICENSE.APACHE) |
| [naga-types](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/naga-types-30.0.2/LICENSE.APACHE) |
| [ndk-sys](https://github.com/rust-mobile/ndk) | 0.6.0+11769913 | MIT OR Apache-2.0 | [Texts](licenses/upstream/ndk-sys-0.6.0+11769913/LICENSE-APACHE) |
| [new_debug_unreachable](https://github.com/mbrubeck/rust-debug-unreachable) | 1.0.6 | MIT | [Texts](licenses/rust/new_debug_unreachable-1.0.6/LICENSE-MIT) |
| [nix](https://github.com/nix-rust/nix) | 0.32.0 | MIT | [Texts](licenses/rust/nix-0.32.0/LICENSE) |
| [no_std_io2](https://github.com/wcampbell0x2a/no-std-io2) | 0.9.4 | Apache-2.0 OR MIT | [Texts](licenses/rust/no_std_io2-0.9.4/LICENSE-APACHE) |
| [nom](https://github.com/Geal/nom) | 7.1.3 | MIT | [Texts](licenses/rust/nom-7.1.3/LICENSE) |
| [nom](https://github.com/rust-bakery/nom) | 8.0.0 | MIT | [Texts](licenses/rust/nom-8.0.0/LICENSE) |
| [noop_proc_macro](https://github.com/lu-zero/noop_proc_macro) | 0.3.0 | MIT | [Texts](licenses/rust/noop_proc_macro-0.3.0/LICENSE) |
| [normpath](https://github.com/dylni/normpath) | 1.5.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/normpath-1.5.2/COPYRIGHT) |
| [notify-rust](https://github.com/hoodie/notify-rust) | 4.19.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/notify-rust-4.19.1/LICENSE-Apache) |
| [ntapi](https://github.com/MSxDOS/ntapi) | 0.4.3 | Apache-2.0 OR MIT | [Texts](licenses/rust/ntapi-0.4.3/LICENSE-APACHE) |
| [num](https://github.com/rust-num/num) | 0.4.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-0.4.3/LICENSE-APACHE) |
| [num-bigint](https://github.com/rust-num/num-bigint) | 0.4.8 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-bigint-0.4.8/LICENSE-APACHE) |
| [num-bigint-dig](https://github.com/dignifiedquire/num-bigint) | 0.9.1 | MIT/Apache-2.0 | [Texts](licenses/rust/num-bigint-dig-0.9.1/LICENSE-APACHE) |
| [num-complex](https://github.com/rust-num/num-complex) | 0.4.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-complex-0.4.6/LICENSE-APACHE) |
| [num-conv](https://github.com/jhpratt/num-conv) | 0.2.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-conv-0.2.2/LICENSE-Apache) |
| [num-derive](https://github.com/rust-num/num-derive) | 0.4.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-derive-0.4.2/LICENSE-APACHE) |
| [num-integer](https://github.com/rust-num/num-integer) | 0.1.47 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-integer-0.1.47/LICENSE-APACHE) |
| [num-iter](https://github.com/rust-num/num-iter) | 0.1.46 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-iter-0.1.46/LICENSE-APACHE) |
| [num-rational](https://github.com/rust-num/num-rational) | 0.4.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-rational-0.4.2/LICENSE-APACHE) |
| [num-traits](https://github.com/rust-num/num-traits) | 0.2.19 | MIT OR Apache-2.0 | [Texts](licenses/rust/num-traits-0.2.19/LICENSE-APACHE) |
| [num_cpus](https://github.com/seanmonstar/num_cpus) | 1.17.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/num_cpus-1.17.0/LICENSE-APACHE) |
| [objc](http://github.com/SSheldon/rust-objc) | 0.2.7 | MIT | [Texts](licenses/rust/objc-0.2.7/LICENSE.txt) |
| [objc-foundation](http://github.com/SSheldon/rust-objc-foundation) | 0.1.1 | MIT | [Texts](licenses/upstream/objc-foundation-0.1.1/PACKAGE-NOTICE.txt) |
| [objc-sys](https://github.com/madsmtm/objc2) | 0.3.5 | MIT | [Texts](licenses/upstream/objc-sys-0.3.5/LICENSE.txt) |
| [objc2](https://github.com/madsmtm/objc2) | 0.5.3 | MIT | [Texts](licenses/upstream/objc2-0.5.3/LICENSE.txt) |
| [objc2](https://github.com/madsmtm/objc2) | 0.6.5 | MIT | [Texts](licenses/upstream/objc2-0.6.5/LICENSE.md) |
| [objc2-app-kit](https://github.com/madsmtm/objc2) | 0.2.2 | MIT | [Texts](licenses/upstream/objc2-app-kit-0.2.2/LICENSE.txt) |
| [objc2-app-kit](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-app-kit-0.3.2/LICENSE.md) |
| [objc2-core-data](https://github.com/madsmtm/objc2) | 0.2.2 | MIT | [Texts](licenses/upstream/objc2-core-data-0.2.2/LICENSE.txt) |
| [objc2-core-foundation](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-core-foundation-0.3.2/LICENSE.md) |
| [objc2-core-graphics](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-core-graphics-0.3.2/LICENSE.md) |
| [objc2-core-image](https://github.com/madsmtm/objc2) | 0.2.2 | MIT | [Texts](licenses/upstream/objc2-core-image-0.2.2/LICENSE.txt) |
| [objc2-core-text](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-core-text-0.3.2/LICENSE.md) |
| [objc2-core-video](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-core-video-0.3.2/LICENSE.md) |
| [objc2-encode](https://github.com/madsmtm/objc2) | 4.1.0 | MIT | [Texts](licenses/upstream/objc2-encode-4.1.0/LICENSE.md) |
| [objc2-foundation](https://github.com/madsmtm/objc2) | 0.2.2 | MIT | [Texts](licenses/rust/objc2-foundation-0.2.2/src/copying.rs) |
| [objc2-foundation](https://github.com/madsmtm/objc2) | 0.3.2 | MIT | [Texts](licenses/rust/objc2-foundation-0.3.2/src/copying.rs) |
| [objc2-io-kit](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-io-kit-0.3.2/LICENSE.md) |
| [objc2-io-surface](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-io-surface-0.3.2/LICENSE.md) |
| [objc2-metal](https://github.com/madsmtm/objc2) | 0.2.2 | MIT | [Texts](licenses/upstream/objc2-metal-0.2.2/LICENSE.txt) |
| [objc2-metal](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-metal-0.3.2/LICENSE.md) |
| [objc2-quartz-core](https://github.com/madsmtm/objc2) | 0.2.2 | MIT | [Texts](licenses/upstream/objc2-quartz-core-0.2.2/LICENSE.txt) |
| [objc2-quartz-core](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-quartz-core-0.3.2/LICENSE.md) |
| [objc2-security](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-security-0.3.2/LICENSE.md) |
| [objc2-ui-kit](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-ui-kit-0.3.2/LICENSE.md) |
| [objc2-uniform-type-identifiers](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-uniform-type-identifiers-0.3.2/LICENSE.md) |
| [objc2-user-notifications](https://github.com/madsmtm/objc2) | 0.3.2 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/upstream/objc2-user-notifications-0.3.2/LICENSE.md) |
| [objc_exception](http://github.com/SSheldon/rust-objc-exception) | 0.1.2 | MIT | [Texts](licenses/upstream/objc_exception-0.1.2/PACKAGE-NOTICE.txt) |
| [objc_id](http://github.com/SSheldon/rust-objc-id) | 0.1.1 | MIT | [Texts](licenses/upstream/objc_id-0.1.1/PACKAGE-NOTICE.txt) |
| [object](https://github.com/gimli-rs/object) | 0.40.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/object-0.40.0/LICENSE-APACHE) |
| [once_cell](https://github.com/matklad/once_cell) | 1.21.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/once_cell-1.21.4/LICENSE-APACHE) |
| [oo7](https://github.com/linux-credentials/oo7) | 0.6.0 | MIT | [Texts](licenses/rust/oo7-0.6.0/LICENSE) |
| [open](https://github.com/Byron/open-rs) | 5.4.5 | MIT | [Texts](licenses/rust/open-5.4.5/LICENSE.md) |
| [openssl-probe](https://github.com/rustls/openssl-probe) | 0.2.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/openssl-probe-0.2.2/LICENSE-APACHE) |
| [option-ext](https://github.com/soc/option-ext.git) | 0.2.0 | MPL-2.0 | [Texts](licenses/rust/option-ext-0.2.0/LICENSE.txt) |
| [ordered-float](https://github.com/reem/rust-ordered-float) | 5.5.1 | MIT | [Texts](licenses/rust/ordered-float-5.5.1/LICENSE-MIT) |
| [ordered-stream](https://github.com/z-galaxy/ordered-stream) | 0.2.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/ordered-stream-0.2.1/LICENSE-APACHE) |
| [parking](https://github.com/smol-rs/parking) | 2.2.1 | Apache-2.0 OR MIT | [Texts](licenses/rust/parking-2.2.1/LICENSE-APACHE) |
| [parking_lot](https://github.com/Amanieu/parking_lot) | 0.12.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/parking_lot-0.12.5/LICENSE-APACHE) |
| [parking_lot_core](https://github.com/Amanieu/parking_lot) | 0.9.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/parking_lot_core-0.9.12/LICENSE-APACHE) |
| [paste](https://github.com/dtolnay/paste) | 1.0.15 | MIT OR Apache-2.0 | [Texts](licenses/rust/paste-1.0.15/LICENSE-APACHE) |
| [pastey](https://github.com/as1100k/pastey) | 0.1.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/pastey-0.1.1/LICENSE-APACHE) |
| [pathfinder_geometry](https://github.com/servo/pathfinder) | 0.5.1 | MIT/Apache-2.0 | [Texts](licenses/upstream/pathfinder_geometry-0.5.1/PACKAGE-NOTICE.txt) |
| [pathfinder_simd](https://github.com/servo/pathfinder) | 0.5.7 | MIT OR Apache-2.0 | [Texts](licenses/upstream/pathfinder_simd-0.5.7/LICENSE-APACHE) |
| [pbkdf2](https://github.com/RustCrypto/password-hashes/tree/master/pbkdf2) | 0.12.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/pbkdf2-0.12.2/LICENSE-APACHE) |
| [percent-encoding](https://github.com/servo/rust-url/) | 2.3.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/percent-encoding-2.3.2/LICENSE-APACHE) |
| [phf](https://github.com/rust-phf/rust-phf) | 0.14.0 | MIT | [Texts](licenses/rust/phf-0.14.0/LICENSE) |
| [phf_generator](https://github.com/rust-phf/rust-phf) | 0.14.0 | MIT | [Texts](licenses/rust/phf_generator-0.14.0/LICENSE) |
| [phf_macros](https://github.com/rust-phf/rust-phf) | 0.14.0 | MIT | [Texts](licenses/rust/phf_macros-0.14.0/LICENSE) |
| [phf_shared](https://github.com/rust-phf/rust-phf) | 0.14.0 | MIT | [Texts](licenses/rust/phf_shared-0.14.0/LICENSE) |
| [pico-args](https://github.com/RazrFalcon/pico-args) | 0.5.0 | MIT | [Texts](licenses/rust/pico-args-0.5.0/LICENSE) |
| [pin-project](https://github.com/taiki-e/pin-project) | 1.2.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/pin-project-1.2.0/LICENSE-APACHE) |
| [pin-project-internal](https://github.com/taiki-e/pin-project) | 1.2.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/pin-project-internal-1.2.0/LICENSE-APACHE) |
| [pin-project-lite](https://github.com/taiki-e/pin-project-lite) | 0.2.19 | Apache-2.0 OR MIT | [Texts](licenses/rust/pin-project-lite-0.2.19/LICENSE-APACHE) |
| [piper](https://github.com/smol-rs/piper) | 0.2.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/piper-0.2.5/LICENSE-APACHE) |
| [pkg-config](https://github.com/rust-lang/pkg-config-rs) | 0.3.34 | MIT OR Apache-2.0 | [Texts](licenses/rust/pkg-config-0.3.34/LICENSE-APACHE) |
| [plain](https://github.com/randomites/plain) | 0.2.3 | MIT/Apache-2.0 | [Texts](licenses/rust/plain-0.2.3/LICENSE-APACHE) |
| [png](https://github.com/image-rs/image-png) | 0.18.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/png-0.18.1/LICENSE-APACHE) |
| [polling](https://github.com/smol-rs/polling) | 3.12.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/polling-3.12.0/LICENSE-APACHE) |
| [pollster](https://github.com/zesterer/pollster) | 0.4.0 | Apache-2.0/MIT | [Texts](licenses/rust/pollster-0.4.0/LICENSE-APACHE) |
| [polycool](https://github.com/linebender/kurbo) | 0.4.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/polycool-0.4.0/LICENSE-APACHE) |
| [portable-atomic](https://github.com/taiki-e/portable-atomic) | 1.15.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/portable-atomic-1.15.0/LICENSE-APACHE) |
| [portable-atomic-util](https://github.com/taiki-e/portable-atomic-util) | 0.2.8 | Apache-2.0 OR MIT | [Texts](licenses/rust/portable-atomic-util-0.2.8/LICENSE-APACHE) |
| [potential_utf](https://github.com/unicode-org/icu4x) | 0.1.6 | Unicode-3.0 | [Texts](licenses/rust/potential_utf-0.1.6/LICENSE) |
| [powerfmt](https://github.com/jhpratt/powerfmt) | 0.2.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/powerfmt-0.2.1/LICENSE-Apache) |
| [ppv-lite86](https://github.com/cryptocorrosion/cryptocorrosion) | 0.2.21 | MIT OR Apache-2.0 | [Texts](licenses/rust/ppv-lite86-0.2.21/LICENSE-APACHE) |
| [presser](https://github.com/EmbarkStudios/presser) | 0.3.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/presser-0.3.1/LICENSE-APACHE) |
| [proc-macro-crate](https://github.com/bkchr/proc-macro-crate) | 3.5.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/proc-macro-crate-3.5.0/LICENSE-APACHE) |
| [proc-macro2](https://github.com/dtolnay/proc-macro2) | 1.0.107 | MIT OR Apache-2.0 | [Texts](licenses/rust/proc-macro2-1.0.107/LICENSE-APACHE) |
| [profiling](https://github.com/aclysma/profiling) | 1.0.18 | MIT OR Apache-2.0 | [Texts](licenses/upstream/profiling-1.0.18/LICENSE-APACHE) |
| [profiling-procmacros](https://github.com/aclysma/profiling) | 1.0.18 | MIT OR Apache-2.0 | [Texts](licenses/upstream/profiling-procmacros-1.0.18/LICENSE-APACHE) |
| [pxfm](https://github.com/awxkee/pxfm) | 0.2.2 | BSD-3-Clause OR Apache-2.0 | [Texts](licenses/rust/pxfm-0.2.2/LICENSE-APACHE.md) |
| [qoi](https://github.com/aldanor/qoi-rust) | 0.4.1 | MIT/Apache-2.0 | [Texts](licenses/rust/qoi-0.4.1/LICENSE-APACHE) |
| [quick-error](http://github.com/tailhook/quick-error) | 2.0.1 | MIT/Apache-2.0 | [Texts](licenses/rust/quick-error-2.0.1/LICENSE-APACHE) |
| [quick-xml](https://github.com/tafia/quick-xml) | 0.41.0 | MIT | [Texts](licenses/rust/quick-xml-0.41.0/LICENSE-MIT.md) |
| [quinn](https://github.com/quinn-rs/quinn) | 0.11.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/quinn-0.11.12/LICENSE-APACHE) |
| [quinn-proto](https://github.com/quinn-rs/quinn) | 0.11.19 | MIT OR Apache-2.0 | [Texts](licenses/rust/quinn-proto-0.11.19/LICENSE-APACHE) |
| [quinn-udp](https://github.com/quinn-rs/quinn) | 0.5.16 | MIT OR Apache-2.0 | [Texts](licenses/rust/quinn-udp-0.5.16/LICENSE-APACHE) |
| [quote](https://github.com/dtolnay/quote) | 1.0.47 | MIT OR Apache-2.0 | [Texts](licenses/rust/quote-1.0.47/LICENSE-APACHE) |
| [r-efi](https://github.com/r-efi/r-efi) | 5.3.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later | [Texts](licenses/rust/r-efi-5.3.0/AUTHORS) |
| [r-efi](https://github.com/r-efi/r-efi) | 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later | [Texts](licenses/rust/r-efi-7.2.0/AUTHORS) |
| [rand](https://github.com/rust-random/rand) | 0.10.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand-0.10.5/COPYRIGHT) |
| [rand](https://github.com/rust-random/rand) | 0.8.8 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand-0.8.8/COPYRIGHT) |
| [rand](https://github.com/rust-random/rand) | 0.9.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand-0.9.5/COPYRIGHT) |
| [rand_chacha](https://github.com/rust-random/rand) | 0.3.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand_chacha-0.3.1/COPYRIGHT) |
| [rand_chacha](https://github.com/rust-random/rand) | 0.9.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand_chacha-0.9.0/COPYRIGHT) |
| [rand_core](https://github.com/rust-random/rand_core) | 0.10.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand_core-0.10.1/COPYRIGHT) |
| [rand_core](https://github.com/rust-random/rand) | 0.6.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand_core-0.6.4/COPYRIGHT) |
| [rand_core](https://github.com/rust-random/rand) | 0.9.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand_core-0.9.5/COPYRIGHT) |
| [rand_pcg](https://github.com/rust-random/rngs) | 0.10.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/rand_pcg-0.10.3/COPYRIGHT) |
| [range-alloc](https://github.com/gfx-rs/range-alloc) | 0.1.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/range-alloc-0.1.5/LICENSE.APACHE) |
| [rangemap](https://github.com/jeffparsons/rangemap) | 1.10.0 | MIT/Apache-2.0 | [Texts](licenses/rust/rangemap-1.10.0/LICENSE-APACHE) |
| [rav1e](https://github.com/xiph/rav1e/) | 0.8.1 | BSD-2-Clause | [Texts](licenses/rust/rav1e-0.8.1/LICENSE) |
| [ravif](https://github.com/kornelski/cavif-rs) | 0.13.0 | BSD-3-Clause | [Texts](licenses/rust/ravif-0.13.0/LICENSE) |
| [raw-window-handle](https://github.com/rust-windowing/raw-window-handle) | 0.6.2 | MIT OR Apache-2.0 OR Zlib | [Texts](licenses/rust/raw-window-handle-0.6.2/LICENSE-APACHE.md) |
| [raw-window-metal](https://github.com/rust-windowing/raw-window-metal) | 1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/raw-window-metal-1.1.0/LICENSE-APACHE) |
| [rayon](https://github.com/rayon-rs/rayon) | 1.12.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/rayon-1.12.0/LICENSE-APACHE) |
| [rayon-core](https://github.com/rayon-rs/rayon) | 1.13.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/rayon-core-1.13.0/LICENSE-APACHE) |
| [read-fonts](https://github.com/googlefonts/fontations) | 0.37.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/read-fonts-0.37.0/LICENSE-APACHE) |
| [read-fonts](https://github.com/googlefonts/fontations) | 0.41.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/read-fonts-0.41.0/LICENSE-APACHE) |
| [read-fonts](https://github.com/googlefonts/fontations) | 0.47.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/read-fonts-0.47.0/LICENSE-APACHE) |
| [redox_syscall](https://gitlab.redox-os.org/redox-os/syscall) | 0.5.18 | MIT | [Texts](licenses/rust/redox_syscall-0.5.18/LICENSE) |
| [redox_users](https://gitlab.redox-os.org/redox-os/users) | 0.4.6 | MIT | [Texts](licenses/rust/redox_users-0.4.6/LICENSE) |
| [redox_users](https://gitlab.redox-os.org/redox-os/users) | 0.5.3 | MIT | [Texts](licenses/rust/redox_users-0.5.3/LICENSE) |
| [ref-cast](https://github.com/dtolnay/ref-cast) | 1.0.27 | MIT OR Apache-2.0 | [Texts](licenses/rust/ref-cast-1.0.27/LICENSE-APACHE) |
| [ref-cast-impl](https://github.com/dtolnay/ref-cast) | 1.0.27 | MIT OR Apache-2.0 | [Texts](licenses/rust/ref-cast-impl-1.0.27/LICENSE-APACHE) |
| [regex](https://github.com/rust-lang/regex) | 1.13.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/regex-1.13.2/LICENSE-APACHE) |
| [regex-automata](https://github.com/rust-lang/regex) | 0.4.19 | MIT OR Apache-2.0 | [Texts](licenses/rust/regex-automata-0.4.19/LICENSE-APACHE) |
| [regex-syntax](https://github.com/rust-lang/regex) | 0.8.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/regex-syntax-0.8.12/LICENSE-APACHE) |
| [renderdoc-sys](https://github.com/ebkalderon/renderdoc-rs) | 1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/renderdoc-sys-1.1.0/LICENSE-APACHE) |
| [reqwest](https://github.com/seanmonstar/reqwest) | 0.13.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/reqwest-0.13.5/LICENSE-APACHE) |
| [resvg](https://github.com/linebender/resvg) | 0.49.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/resvg-0.49.0/LICENSE-APACHE) |
| [rgb](https://github.com/kornelski/rust-rgb) | 0.8.53 | MIT | [Texts](licenses/rust/rgb-0.8.53/LICENSE) |
| [ring](https://github.com/briansmith/ring) | 0.17.14 | Apache-2.0 AND ISC | [Texts](licenses/rust/ring-0.17.14/LICENSE) |
| [roxmltree](https://github.com/RazrFalcon/roxmltree) | 0.21.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/roxmltree-0.21.3/LICENSE-APACHE) |
| [rsqlite-vfs](https://github.com/Spxg/sqlite-wasm-rs) | 0.2.0 | MIT | [Texts](licenses/upstream/rsqlite-vfs-0.2.0/LICENSE) |
| [rusqlite](https://github.com/rusqlite/rusqlite) | 0.44.0 | MIT | [Texts](licenses/rust/rusqlite-0.44.0/LICENSE) |
| [rustc-demangle](https://github.com/rust-lang/rustc-demangle) | 0.1.28 | MIT/Apache-2.0 | [Texts](licenses/rust/rustc-demangle-0.1.28/LICENSE-APACHE) |
| [rustc-hash](https://github.com/rust-lang-nursery/rustc-hash) | 1.1.0 | Apache-2.0/MIT | [Texts](licenses/rust/rustc-hash-1.1.0/LICENSE-APACHE) |
| [rustc-hash](https://github.com/rust-lang/rustc-hash) | 2.1.5 | Apache-2.0 OR MIT | [Texts](licenses/rust/rustc-hash-2.1.5/LICENSE-APACHE) |
| [rustc_version](https://github.com/djc/rustc-version-rs) | 0.4.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/rustc_version-0.4.1/LICENSE-APACHE) |
| [rustix](https://github.com/bytecodealliance/rustix) | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | [Texts](licenses/rust/rustix-1.1.6/COPYRIGHT) |
| [rustls](https://github.com/rustls/rustls) | 0.23.49 | Apache-2.0 OR ISC OR MIT | [Texts](licenses/rust/rustls-0.23.49/LICENSE-APACHE) |
| [rustls-native-certs](https://github.com/rustls/rustls-native-certs) | 0.8.5 | Apache-2.0 OR ISC OR MIT | [Texts](licenses/rust/rustls-native-certs-0.8.5/LICENSE) |
| [rustls-pki-types](https://github.com/rustls/pki-types) | 1.16.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/rustls-pki-types-1.16.0/LICENSE-APACHE) |
| [rustls-platform-verifier](https://github.com/rustls/rustls-platform-verifier) | 0.7.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/rustls-platform-verifier-0.7.1/LICENSE-APACHE) |
| [rustls-platform-verifier-android](https://github.com/rustls/rustls-platform-verifier) | 0.2.0 | MIT OR Apache-2.0 | [Texts](licenses/upstream/rustls-platform-verifier-android-0.2.0/LICENSE-APACHE) |
| [rustls-webpki](https://github.com/rustls/webpki) | 0.103.17 | ISC | [Texts](licenses/rust/rustls-webpki-0.103.17/LICENSE) |
| [rustversion](https://github.com/dtolnay/rustversion) | 1.0.23 | MIT OR Apache-2.0 | [Texts](licenses/rust/rustversion-1.0.23/LICENSE-APACHE) |
| [ryu](https://github.com/dtolnay/ryu) | 1.0.23 | Apache-2.0 OR BSL-1.0 | [Texts](licenses/rust/ryu-1.0.23/LICENSE-APACHE) |
| [same-file](https://github.com/BurntSushi/same-file) | 1.0.6 | Unlicense/MIT | [Texts](licenses/rust/same-file-1.0.6/COPYING) |
| [schannel](https://github.com/steffengy/schannel-rs) | 0.1.31 | MIT | [Texts](licenses/rust/schannel-0.1.31/LICENSE.md) |
| [schemars](https://github.com/GREsau/schemars) | 1.2.3 | MIT | [Texts](licenses/rust/schemars-1.2.3/LICENSE) |
| [schemars_derive](https://github.com/GREsau/schemars) | 1.2.3 | MIT | [Texts](licenses/rust/schemars_derive-1.2.3/LICENSE) |
| [scoped-tls](https://github.com/alexcrichton/scoped-tls) | 1.0.1 | MIT/Apache-2.0 | [Texts](licenses/rust/scoped-tls-1.0.1/LICENSE-APACHE) |
| [scopeguard](https://github.com/bluss/scopeguard) | 1.2.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/scopeguard-1.2.0/LICENSE-APACHE) |
| [screencapturekit](https://github.com/svtlabs/screencapturekit-rs/tree/main/screencapturekit) | 0.2.8 | MIT OR Apache-2.0 | [Texts](licenses/upstream/screencapturekit-0.2.8/LICENSE-APACHE) |
| [screencapturekit-sys](https://github.com/svtlabs/screencapturekit-rs/tree/main/screencapturekit-sys) | 0.2.8 | MIT OR Apache-2.0 | [Texts](licenses/upstream/screencapturekit-sys-0.2.8/LICENSE-APACHE) |
| [scroll](https://github.com/m4b/scroll) | 0.12.0 | MIT | [Texts](licenses/rust/scroll-0.12.0/LICENSE) |
| [scroll_derive](https://github.com/m4b/scroll) | 0.12.1 | MIT | [Texts](licenses/rust/scroll_derive-0.12.1/LICENSE) |
| [seahash](https://gitlab.redox-os.org/redox-os/seahash) | 4.1.0 | MIT | [Texts](licenses/upstream/seahash-4.1.0/PACKAGE-NOTICE.txt) |
| [security-framework](https://github.com/kornelski/rust-security-framework) | 3.7.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/security-framework-3.7.0/LICENSE-APACHE) |
| [security-framework-sys](https://github.com/kornelski/rust-security-framework) | 2.17.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/security-framework-sys-2.17.0/LICENSE-APACHE) |
| [self_cell](https://github.com/Voultapher/self_cell) | 1.3.0 | Apache-2.0 OR GPL-2.0-only | [Texts](licenses/rust/self_cell-1.3.0/LICENSE-APACHE) |
| [semver](https://github.com/dtolnay/semver) | 1.0.28 | MIT OR Apache-2.0 | [Texts](licenses/rust/semver-1.0.28/LICENSE-APACHE) |
| [serde](https://github.com/serde-rs/serde) | 1.0.230 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde-1.0.230/LICENSE-APACHE) |
| [serde_bytes](https://github.com/serde-rs/bytes) | 0.11.19 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_bytes-0.11.19/LICENSE-APACHE) |
| [serde_core](https://github.com/serde-rs/serde) | 1.0.230 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_core-1.0.230/LICENSE-APACHE) |
| [serde_derive](https://github.com/serde-rs/serde) | 1.0.230 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_derive-1.0.230/LICENSE-APACHE) |
| [serde_derive_internals](https://github.com/serde-rs/serde) | 0.30.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_derive_internals-0.30.0/LICENSE-APACHE) |
| [serde_json](https://github.com/serde-rs/json) | 1.0.157 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_json-1.0.157/LICENSE-APACHE) |
| [serde_repr](https://github.com/dtolnay/serde-repr) | 0.1.21 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_repr-0.1.21/LICENSE-APACHE) |
| [serde_spanned](https://github.com/toml-rs/toml) | 0.6.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_spanned-0.6.9/LICENSE-APACHE) |
| [serde_spanned](https://github.com/toml-rs/toml) | 1.1.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/serde_spanned-1.1.3/LICENSE-APACHE) |
| [serde_urlencoded](https://github.com/nox/serde_urlencoded) | 0.7.1 | MIT/Apache-2.0 | [Texts](licenses/rust/serde_urlencoded-0.7.1/LICENSE-APACHE) |
| [sha1](https://github.com/RustCrypto/hashes) | 0.11.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/sha1-0.11.0/LICENSE-APACHE) |
| [sha1_smol](https://github.com/mitsuhiko/sha1-smol) | 1.0.1 | BSD-3-Clause | [Texts](licenses/rust/sha1_smol-1.0.1/AUTHORS) |
| [sha2](https://github.com/RustCrypto/hashes) | 0.10.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/sha2-0.10.9/LICENSE-APACHE) |
| [sha2](https://github.com/RustCrypto/hashes) | 0.11.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/sha2-0.11.3/LICENSE-APACHE) |
| [shlex](https://github.com/comex/rust-shlex) | 2.0.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/shlex-2.0.1/LICENSE-APACHE) |
| [signal-hook-registry](https://github.com/vorner/signal-hook) | 1.4.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/signal-hook-registry-1.4.9/LICENSE-APACHE) |
| [simd-adler32](https://github.com/mcountryman/simd-adler32) | 0.3.10 | MIT | [Texts](licenses/rust/simd-adler32-0.3.10/LICENSE.md) |
| [simd_cesu8](https://github.com/seancroach/simd_cesu8) | 1.2.1 | Apache-2.0 OR MIT | [Texts](licenses/rust/simd_cesu8-1.2.1/LICENSE-APACHE) |
| [simd_helpers](https://github.com/lu-zero/simd_helpers) | 0.1.1 | MIT | [Texts](licenses/rust/simd_helpers-0.1.1/LICENSE) |
| [simdutf8](https://github.com/rusticstuff/simdutf8) | 0.1.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/simdutf8-0.1.5/LICENSE-Apache) |
| [simplecss](https://github.com/linebender/simplecss) | 0.2.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/simplecss-0.2.2/AUTHORS) |
| [siphasher](https://github.com/jedisct1/rust-siphash) | 1.0.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/siphasher-1.0.5/COPYING) |
| [skrifa](https://github.com/googlefonts/fontations) | 0.40.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/skrifa-0.40.0/LICENSE-APACHE) |
| [skrifa](https://github.com/googlefonts/fontations) | 0.44.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/skrifa-0.44.0/LICENSE-APACHE) |
| [skrifa](https://github.com/googlefonts/fontations) | 0.50.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/skrifa-0.50.0/LICENSE-APACHE) |
| [slab](https://github.com/tokio-rs/slab) | 0.4.12 | MIT | [Texts](licenses/rust/slab-0.4.12/LICENSE) |
| [slotmap](https://github.com/orlp/slotmap) | 1.1.1 | Zlib | [Texts](licenses/rust/slotmap-1.1.1/LICENSE) |
| [smallvec](https://github.com/smallvec/smallvec) | 1.16.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/smallvec-1.16.7/LICENSE-APACHE) |
| [smawk](https://github.com/mgeisler/smawk) | 0.3.3 | MIT | [Texts](licenses/rust/smawk-0.3.3/LICENSE) |
| [smol](https://github.com/smol-rs/smol) | 2.0.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/smol-2.0.2/LICENSE-APACHE) |
| [smol_str](https://github.com/rust-lang/rust-analyzer/tree/master/lib/smol_str) | 0.3.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/smol_str-0.3.7/LICENSE-APACHE) |
| [socket2](https://github.com/rust-lang/socket2) | 0.6.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/socket2-0.6.7/LICENSE-APACHE) |
| [spin](https://github.com/mvdnes/spin-rs.git) | 0.10.1 | MIT | [Texts](licenses/rust/spin-0.10.1/LICENSE) |
| [spin](https://github.com/mvdnes/spin-rs.git) | 0.9.9 | MIT | [Texts](licenses/rust/spin-0.9.9/LICENSE) |
| [spirv](https://github.com/gfx-rs/rspirv) | 0.4.0+sdk-1.4.341.0 | Apache-2.0 | [Texts](licenses/upstream/spirv-0.4.0+sdk-1.4.341.0/LICENSE) |
| [sqlite-wasm-rs](https://github.com/Spxg/sqlite-wasm-rs) | 0.7.1 | MIT | [Texts](licenses/rust/sqlite-wasm-rs-0.7.1/LICENSE) |
| [stable_deref_trait](https://github.com/storyyeller/stable_deref_trait) | 1.2.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/stable_deref_trait-1.2.1/LICENSE-APACHE) |
| [static_assertions](https://github.com/nvzqz/static-assertions-rs) | 1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/static_assertions-1.1.0/LICENSE-APACHE) |
| [strict-num](https://github.com/RazrFalcon/strict-num) | 0.1.1 | MIT | [Texts](licenses/rust/strict-num-0.1.1/LICENSE) |
| [strsim](https://github.com/rapidfuzz/strsim-rs) | 0.11.1 | MIT | [Texts](licenses/rust/strsim-0.11.1/LICENSE) |
| [strum](https://github.com/Peternator7/strum) | 0.28.0 | MIT | [Texts](licenses/rust/strum-0.28.0/LICENSE) |
| [strum_macros](https://github.com/Peternator7/strum) | 0.28.0 | MIT | [Texts](licenses/rust/strum_macros-0.28.0/LICENSE) |
| [subtle](https://github.com/dalek-cryptography/subtle) | 2.6.1 | BSD-3-Clause | [Texts](licenses/rust/subtle-2.6.1/LICENSE) |
| [svg_fmt](https://github.com/nical/rust_debug) | 0.4.5 | MIT/Apache-2.0 | [Texts](licenses/upstream/svg_fmt-0.4.5/LICENSE) |
| [svgtypes](https://github.com/linebender/svgtypes) | 0.16.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/svgtypes-0.16.2/AUTHORS) |
| [swash](https://github.com/dfrg/swash) | 0.2.11 | Apache-2.0 OR MIT | [Texts](licenses/rust/swash-0.2.11/LICENSE-APACHE) |
| [syn](https://github.com/dtolnay/syn) | 2.0.119 | MIT OR Apache-2.0 | [Texts](licenses/rust/syn-2.0.119/LICENSE-APACHE) |
| [syn](https://github.com/dtolnay/syn) | 3.0.10 | MIT OR Apache-2.0 | [Texts](licenses/rust/syn-3.0.10/LICENSE-APACHE) |
| [sync_wrapper](https://github.com/Actyx/sync_wrapper) | 1.0.3 | Apache-2.0 | [Texts](licenses/rust/sync_wrapper-1.0.3/LICENSE) |
| [synstructure](https://github.com/mystor/synstructure) | 0.14.0 | MIT | [Texts](licenses/rust/synstructure-0.14.0/LICENSE) |
| [sys-locale](https://github.com/1Password/sys-locale) | 0.3.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/sys-locale-0.3.2/LICENSE-APACHE) |
| [sysinfo](https://github.com/GuillaumeGomez/sysinfo) | 0.31.4 | MIT | [Texts](licenses/rust/sysinfo-0.31.4/LICENSE) |
| [sysinfo](https://github.com/GuillaumeGomez/sysinfo) | 0.40.5 | MIT | [Texts](licenses/rust/sysinfo-0.40.5/LICENSE) |
| [taffy](https://github.com/DioxusLabs/taffy) | 0.16.1 | MIT | [Texts](licenses/upstream/taffy-0.16.1/LICENSE) |
| [tagptr](https://github.com/oliver-giersch/tagptr.git) | 0.2.0 | MIT/Apache-2.0 | [Texts](licenses/rust/tagptr-0.2.0/LICENSE-APACHE) |
| [tao-core-video-sys](https://crates.io/crates/tao-core-video-sys/0.2.0) | 0.2.0 | MIT | [Texts](licenses/rust/tao-core-video-sys-0.2.0/LICENSE) |
| [target-features](https://github.com/calebzulawski/target-features) | 0.1.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/target-features-0.1.6/LICENSE-APACHE) |
| [target-lexicon](https://github.com/bytecodealliance/target-lexicon) | 0.13.6 | Apache-2.0 WITH LLVM-exception | [Texts](licenses/rust/target-lexicon-0.13.6/LICENSE) |
| [tauri-winrt-notification](https://github.com/tauri-apps/winrt-notification) | 0.8.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/tauri-winrt-notification-0.8.1/LICENSE.spdx) |
| [tempfile](https://github.com/Stebalien/tempfile) | 3.27.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/tempfile-3.27.0/LICENSE-APACHE) |
| [termcolor](https://github.com/BurntSushi/termcolor) | 1.4.1 | Unlicense OR MIT | [Texts](licenses/rust/termcolor-1.4.1/COPYING) |
| [textwrap](https://github.com/mgeisler/textwrap) | 0.16.4 | MIT | [Texts](licenses/rust/textwrap-0.16.4/LICENSE) |
| [thiserror](https://github.com/dtolnay/thiserror) | 1.0.69 | MIT OR Apache-2.0 | [Texts](licenses/rust/thiserror-1.0.69/LICENSE-APACHE) |
| [thiserror](https://github.com/dtolnay/thiserror) | 2.0.21 | MIT OR Apache-2.0 | [Texts](licenses/rust/thiserror-2.0.21/LICENSE-APACHE) |
| [thiserror-impl](https://github.com/dtolnay/thiserror) | 1.0.69 | MIT OR Apache-2.0 | [Texts](licenses/rust/thiserror-impl-1.0.69/LICENSE-APACHE) |
| [thiserror-impl](https://github.com/dtolnay/thiserror) | 2.0.21 | MIT OR Apache-2.0 | [Texts](licenses/rust/thiserror-impl-2.0.21/LICENSE-APACHE) |
| [tiff](https://github.com/image-rs/image-tiff) | 0.11.3 | MIT | [Texts](licenses/rust/tiff-0.11.3/LICENSE) |
| [time](https://github.com/time-rs/time) | 0.3.55 | MIT OR Apache-2.0 | [Texts](licenses/rust/time-0.3.55/LICENSE-Apache) |
| [time-core](https://github.com/time-rs/time) | 0.1.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/time-core-0.1.9/LICENSE-Apache) |
| [tiny-keccak](https://github.com/debris/tiny-keccak) | 2.0.2 | CC0-1.0 | [Texts](licenses/rust/tiny-keccak-2.0.2/LICENSE) |
| [tiny-skia](https://github.com/linebender/tiny-skia) | 0.12.0 | BSD-3-Clause | [Texts](licenses/rust/tiny-skia-0.12.0/LICENSE) |
| [tiny-skia-path](https://github.com/linebender/tiny-skia/tree/master/path) | 0.12.0 | BSD-3-Clause | [Texts](licenses/rust/tiny-skia-path-0.12.0/LICENSE) |
| [tinystr](https://github.com/unicode-org/icu4x) | 0.8.5 | Unicode-3.0 | [Texts](licenses/rust/tinystr-0.8.5/LICENSE) |
| [tinyvec](https://github.com/Lokathor/tinyvec) | 1.13.3 | Zlib OR Apache-2.0 OR MIT | [Texts](licenses/rust/tinyvec-1.13.3/LICENSE-APACHE.md) |
| [tokio](https://github.com/tokio-rs/tokio) | 1.55.0 | MIT | [Texts](licenses/rust/tokio-1.55.0/LICENSE) |
| [tokio-macros](https://github.com/tokio-rs/tokio) | 2.7.2 | MIT | [Texts](licenses/rust/tokio-macros-2.7.2/LICENSE) |
| [tokio-rustls](https://github.com/rustls/tokio-rustls) | 0.26.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/tokio-rustls-0.26.6/LICENSE-APACHE) |
| [tokio-tungstenite](https://github.com/snapview/tokio-tungstenite) | 0.30.0 | MIT | [Texts](licenses/rust/tokio-tungstenite-0.30.0/LICENSE) |
| [tokio-util](https://github.com/tokio-rs/tokio) | 0.7.20 | MIT | [Texts](licenses/rust/tokio-util-0.7.20/LICENSE) |
| [toml](https://github.com/toml-rs/toml) | 0.8.23 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml-0.8.23/LICENSE-APACHE) |
| [toml](https://github.com/toml-rs/toml) | 1.2.3+spec-1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml-1.2.3+spec-1.1.0/LICENSE-APACHE) |
| [toml_datetime](https://github.com/toml-rs/toml) | 0.6.11 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml_datetime-0.6.11/LICENSE-APACHE) |
| [toml_datetime](https://github.com/toml-rs/toml) | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml_datetime-1.1.3+spec-1.1.0/LICENSE-APACHE) |
| [toml_edit](https://github.com/toml-rs/toml) | 0.22.27 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml_edit-0.22.27/LICENSE-APACHE) |
| [toml_edit](https://github.com/toml-rs/toml) | 0.25.22+spec-1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml_edit-0.25.22+spec-1.1.0/LICENSE-APACHE) |
| [toml_parser](https://github.com/toml-rs/toml) | 1.1.7+spec-1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml_parser-1.1.7+spec-1.1.0/LICENSE-APACHE) |
| [toml_write](https://github.com/toml-rs/toml) | 0.1.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml_write-0.1.2/LICENSE-APACHE) |
| [toml_writer](https://github.com/toml-rs/toml) | 1.2.0+spec-1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/toml_writer-1.2.0+spec-1.1.0/LICENSE-APACHE) |
| [tower](https://github.com/tower-rs/tower) | 0.5.3 | MIT | [Texts](licenses/rust/tower-0.5.3/LICENSE) |
| [tower-http](https://github.com/tower-rs/tower-http) | 0.6.11 | MIT | [Texts](licenses/rust/tower-http-0.6.11/LICENSE) |
| [tower-layer](https://github.com/tower-rs/tower) | 0.3.3 | MIT | [Texts](licenses/rust/tower-layer-0.3.3/LICENSE) |
| [tower-service](https://github.com/tower-rs/tower) | 0.3.3 | MIT | [Texts](licenses/rust/tower-service-0.3.3/LICENSE) |
| [tracing](https://github.com/tokio-rs/tracing) | 0.1.45 | MIT | [Texts](licenses/rust/tracing-0.1.45/LICENSE) |
| [tracing-attributes](https://github.com/tokio-rs/tracing) | 0.1.32 | MIT | [Texts](licenses/rust/tracing-attributes-0.1.32/LICENSE) |
| [tracing-core](https://github.com/tokio-rs/tracing) | 0.1.37 | MIT | [Texts](licenses/rust/tracing-core-0.1.37/LICENSE) |
| [try-lock](https://github.com/seanmonstar/try-lock) | 0.2.5 | MIT | [Texts](licenses/rust/try-lock-0.2.5/LICENSE) |
| [ttf-parser](https://github.com/harfbuzz/ttf-parser) | 0.25.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/ttf-parser-0.25.1/LICENSE-APACHE) |
| [tungstenite](https://github.com/snapview/tungstenite-rs) | 0.30.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/tungstenite-0.30.0/LICENSE-APACHE) |
| [typed-path](https://github.com/chipsenkbeil/typed-path) | 0.13.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/typed-path-0.13.0/LICENSE-APACHE) |
| [typenum](https://github.com/paholg/typenum) | 1.20.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/typenum-1.20.1/LICENSE) |
| [uds_windows](https://github.com/haraldh/rust_uds_windows) | 1.2.1 | MIT | [Texts](licenses/rust/uds_windows-1.2.1/LICENSE) |
| [unicode-bidi](https://github.com/servo/unicode-bidi) | 0.3.18 | MIT OR Apache-2.0 | [Texts](licenses/rust/unicode-bidi-0.3.18/AUTHORS) |
| [unicode-ident](https://github.com/dtolnay/unicode-ident) | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | [Texts](licenses/rust/unicode-ident-1.0.27/LICENSE-APACHE) |
| [unicode-linebreak](https://github.com/axelf4/unicode-linebreak) | 0.1.5 | Apache-2.0 | [Texts](licenses/rust/unicode-linebreak-0.1.5/LICENSE) |
| [unicode-properties](https://github.com/unicode-rs/unicode-properties) | 0.1.5 | (MIT OR Apache-2.0) AND Unicode-3.0 | [Texts](licenses/rust/unicode-properties-0.1.5/COPYRIGHT) |
| [unicode-script](https://github.com/unicode-rs/unicode-script) | 0.5.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/unicode-script-0.5.9/LICENSE-APACHE) |
| [unicode-segmentation](https://github.com/unicode-rs/unicode-segmentation) | 1.14.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/unicode-segmentation-1.14.0/COPYRIGHT) |
| [unicode-vo](https://github.com/RazrFalcon/unicode-vo) | 0.1.0 | MIT/Apache-2.0 | [Texts](licenses/rust/unicode-vo-0.1.0/LICENSE-APACHE) |
| [unicode-width](https://github.com/unicode-rs/unicode-width) | 0.2.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/unicode-width-0.2.3/COPYRIGHT) |
| [uniffi](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi-0.33.0/LICENSE) |
| [uniffi_bindgen](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_bindgen-0.33.0/LICENSE) |
| [uniffi_core](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_core-0.33.0/LICENSE) |
| [uniffi_internal_macros](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_internal_macros-0.33.0/LICENSE) |
| [uniffi_macros](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_macros-0.33.0/LICENSE) |
| [uniffi_meta](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_meta-0.33.0/LICENSE) |
| [uniffi_parse_rs](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_parse_rs-0.33.0/LICENSE) |
| [uniffi_pipeline](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_pipeline-0.33.0/LICENSE) |
| [uniffi_udl](https://github.com/mozilla/uniffi-rs) | 0.33.0 | MPL-2.0 | [Texts](licenses/upstream/uniffi_udl-0.33.0/LICENSE) |
| [untrusted](https://github.com/briansmith/untrusted) | 0.9.0 | ISC | [Texts](licenses/rust/untrusted-0.9.0/LICENSE.txt) |
| [ureq](https://github.com/algesten/ureq) | 3.6.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/ureq-3.6.0/LICENSE-APACHE) |
| [ureq-proto](https://github.com/algesten/ureq-proto) | 0.7.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/ureq-proto-0.7.2/LICENSE-APACHE.txt) |
| [url](https://github.com/servo/rust-url) | 2.5.9 | MIT OR Apache-2.0 | [Texts](licenses/rust/url-2.5.9/LICENSE-APACHE) |
| [usvg](https://github.com/linebender/resvg) | 0.49.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/usvg-0.49.0/LICENSE-APACHE) |
| [utf8-zero](https://github.com/algesten/utf8-zero) | 0.8.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/utf8-zero-0.8.1/LICENSE-APACHE) |
| [utf8_iter](https://github.com/hsivonen/utf8_iter) | 1.1.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/utf8_iter-1.1.0/COPYRIGHT) |
| [utf_types](https://github.com/hsivonen/utf_types) | 1.0.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/utf_types-1.0.0/COPYRIGHT) |
| [uuid](https://github.com/uuid-rs/uuid) | 1.29.3 | Apache-2.0 OR MIT | [Texts](licenses/rust/uuid-1.29.3/LICENSE-APACHE) |
| [v_frame](https://github.com/rust-av/v_frame) | 0.3.9 | BSD-2-Clause | [Texts](licenses/rust/v_frame-0.3.9/LICENSE) |
| [vcpkg](https://github.com/mcgoo/vcpkg-rs) | 0.2.15 | MIT/Apache-2.0 | [Texts](licenses/rust/vcpkg-0.2.15/LICENSE-APACHE) |
| [velopack](https://github.com/velopack/velopack) | 1.3.39-g8d2844f | MIT | [Texts](licenses/upstream/velopack-1.3.39-g8d2844f/LICENSE) |
| [velorra](https://github.com/Dwayne1337/velorra) | 0.3.0 | GPL-3.0-only | [Texts](licenses/rust/velorra-0.3.0/COPYRIGHT) |
| [version_check](https://github.com/SergioBenitez/version_check) | 0.9.5 | MIT/Apache-2.0 | [Texts](licenses/rust/version_check-0.9.5/LICENSE-APACHE) |
| [vswhom](https://github.com/nabijaczleweli/vswhom.rs) | 0.1.0 | MIT | [Texts](licenses/rust/vswhom-0.1.0/LICENSE) |
| [vswhom-sys](https://github.com/nabijaczleweli/vswhom-sys.rs) | 0.1.3 | MIT | [Texts](licenses/rust/vswhom-sys-0.1.3/LICENSE) |
| [wait-timeout](https://github.com/alexcrichton/wait-timeout) | 0.2.1 | MIT/Apache-2.0 | [Texts](licenses/rust/wait-timeout-0.2.1/LICENSE-APACHE) |
| [waitpid-any](https://github.com/oxalica/waitpid-any) | 0.3.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/waitpid-any-0.3.1/LICENSE-APACHE) |
| [waker-fn](https://github.com/smol-rs/waker-fn) | 1.2.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/waker-fn-1.2.0/LICENSE-APACHE) |
| [walkdir](https://github.com/BurntSushi/walkdir) | 2.5.1 | Unlicense/MIT | [Texts](licenses/rust/walkdir-2.5.1/COPYING) |
| [want](https://github.com/seanmonstar/want) | 0.3.2 | MIT | [Texts](licenses/rust/want-0.3.2/LICENSE) |
| [wasi](https://github.com/bytecodealliance/wasi) | 0.11.1+wasi-snapshot-preview1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | [Texts](licenses/rust/wasi-0.11.1+wasi-snapshot-preview1/LICENSE-APACHE) |
| [wasip2](https://github.com/bytecodealliance/wasi-rs) | 1.0.4+wasi-0.2.12 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | [Texts](licenses/rust/wasip2-1.0.4+wasi-0.2.12/LICENSE-APACHE) |
| [wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen) | 0.2.130 | MIT OR Apache-2.0 | [Texts](licenses/rust/wasm-bindgen-0.2.130/LICENSE-APACHE) |
| [wasm-bindgen-futures](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/futures) | 0.4.80 | MIT OR Apache-2.0 | [Texts](licenses/rust/wasm-bindgen-futures-0.4.80/LICENSE-APACHE) |
| [wasm-bindgen-macro](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/macro) | 0.2.130 | MIT OR Apache-2.0 | [Texts](licenses/rust/wasm-bindgen-macro-0.2.130/LICENSE-APACHE) |
| [wasm-bindgen-macro-support](https://github.com/wasm-bindgen/wasm-bindgen/tree/main/crates/macro-support) | 0.2.130 | MIT OR Apache-2.0 | [Texts](licenses/rust/wasm-bindgen-macro-support-0.2.130/LICENSE-APACHE) |
| [wasm-bindgen-shared](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/shared) | 0.2.130 | MIT OR Apache-2.0 | [Texts](licenses/rust/wasm-bindgen-shared-0.2.130/LICENSE-APACHE) |
| [wasm-streams](https://github.com/MattiasBuelens/wasm-streams/) | 0.5.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/wasm-streams-0.5.0/LICENSE-APACHE) |
| [wasm_thread](https://github.com/chemicstry/wasm_thread) | 0.3.3 | Apache-2.0 OR MIT | [Texts](licenses/rust/wasm_thread-0.3.3/LICENSE-APACHE) |
| [wayland-backend](https://github.com/smithay/wayland-rs) | 0.3.17 | MIT | [Texts](licenses/rust/wayland-backend-0.3.17/LICENSE.txt) |
| [wayland-client](https://github.com/smithay/wayland-rs) | 0.31.15 | MIT | [Texts](licenses/rust/wayland-client-0.31.15/LICENSE.txt) |
| [wayland-cursor](https://github.com/smithay/wayland-rs) | 0.31.14 | MIT | [Texts](licenses/rust/wayland-cursor-0.31.14/LICENSE.txt) |
| [wayland-protocols](https://github.com/smithay/wayland-rs) | 0.32.13 | MIT | [Texts](licenses/rust/wayland-protocols-0.32.13/LICENSE.txt) |
| [wayland-protocols-plasma](https://github.com/smithay/wayland-rs) | 0.3.12 | MIT | [Texts](licenses/rust/wayland-protocols-plasma-0.3.12/LICENSE.txt) |
| [wayland-protocols-wlr](https://github.com/smithay/wayland-rs) | 0.3.12 | MIT | [Texts](licenses/rust/wayland-protocols-wlr-0.3.12/LICENSE.txt) |
| [wayland-scanner](https://github.com/smithay/wayland-rs) | 0.31.11 | MIT | [Texts](licenses/rust/wayland-scanner-0.31.11/LICENSE.txt) |
| [wayland-sys](https://github.com/smithay/wayland-rs) | 0.31.11 | MIT | [Texts](licenses/rust/wayland-sys-0.31.11/LICENSE.txt) |
| [web-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/web-sys) | 0.3.107 | MIT OR Apache-2.0 | [Texts](licenses/rust/web-sys-0.3.107/LICENSE-APACHE) |
| [web-time](https://github.com/daxpedda/web-time) | 1.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/web-time-1.1.0/LICENSE-APACHE) |
| [webpki-root-certs](https://github.com/rustls/webpki-roots) | 1.0.12 | CDLA-Permissive-2.0 | [Texts](licenses/rust/webpki-root-certs-1.0.12/LICENSE) |
| [webpki-roots](https://github.com/rustls/webpki-roots) | 0.26.11 | CDLA-Permissive-2.0 | [Texts](licenses/rust/webpki-roots-0.26.11/LICENSE) |
| [webpki-roots](https://github.com/rustls/webpki-roots) | 1.0.12 | CDLA-Permissive-2.0 | [Texts](licenses/rust/webpki-roots-1.0.12/LICENSE) |
| [weedle2](https://github.com/mozilla/uniffi-rs) | 5.0.0 | MIT | [Texts](licenses/rust/weedle2-5.0.0/LICENSE.md) |
| [weezl](https://github.com/image-rs/weezl) | 0.1.12 | MIT OR Apache-2.0 | [Texts](licenses/rust/weezl-0.1.12/LICENSE-APACHE) |
| [wgpu](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-30.0.2/LICENSE.APACHE) |
| [wgpu-core](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-core-30.0.2/LICENSE.APACHE) |
| [wgpu-core-deps-apple](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-core-deps-apple-30.0.2/LICENSE.APACHE) |
| [wgpu-core-deps-emscripten](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-core-deps-emscripten-30.0.2/LICENSE.APACHE) |
| [wgpu-core-deps-wasm](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-core-deps-wasm-30.0.2/LICENSE.APACHE) |
| [wgpu-core-deps-windows-linux-android](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-core-deps-windows-linux-android-30.0.2/LICENSE.APACHE) |
| [wgpu-hal](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-hal-30.0.2/LICENSE.APACHE) |
| [wgpu-naga-bridge](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-naga-bridge-30.0.2/LICENSE.APACHE) |
| [wgpu-types](https://github.com/gfx-rs/wgpu) | 30.0.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/wgpu-types-30.0.2/LICENSE.APACHE) |
| [which](https://github.com/harryfei/which-rs.git) | 8.0.7 | MIT | [Texts](licenses/rust/which-8.0.7/LICENSE.txt) |
| [winapi](https://github.com/retep998/winapi-rs) | 0.3.9 | MIT/Apache-2.0 | [Texts](licenses/rust/winapi-0.3.9/LICENSE-APACHE) |
| [winapi-i686-pc-windows-gnu](https://github.com/retep998/winapi-rs) | 0.4.0 | MIT/Apache-2.0 | [Texts](licenses/upstream/winapi-i686-pc-windows-gnu-0.4.0/LICENSE-APACHE) |
| [winapi-util](https://github.com/BurntSushi/winapi-util) | 0.1.11 | Unlicense OR MIT | [Texts](licenses/rust/winapi-util-0.1.11/COPYING) |
| [winapi-x86_64-pc-windows-gnu](https://github.com/retep998/winapi-rs) | 0.4.0 | MIT/Apache-2.0 | [Texts](licenses/upstream/winapi-x86_64-pc-windows-gnu-0.4.0/LICENSE-APACHE) |
| [windows](https://github.com/microsoft/windows-rs) | 0.57.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-0.57.0/license-apache-2.0) |
| [windows](https://github.com/microsoft/windows-rs) | 0.61.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-0.61.3/license-apache-2.0) |
| [windows](https://github.com/microsoft/windows-rs) | 0.62.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-0.62.2/license-apache-2.0) |
| [windows-capture](https://github.com/NiiightmareXD/windows-capture) | 1.5.0 | MIT | [Texts](licenses/rust/windows-capture-1.5.0/LICENCE) |
| [windows-collections](https://github.com/microsoft/windows-rs) | 0.2.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-collections-0.2.0/license-apache-2.0) |
| [windows-collections](https://github.com/microsoft/windows-rs) | 0.3.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-collections-0.3.2/license-apache-2.0) |
| [windows-core](https://github.com/microsoft/windows-rs) | 0.57.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-core-0.57.0/license-apache-2.0) |
| [windows-core](https://github.com/microsoft/windows-rs) | 0.61.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-core-0.61.2/license-apache-2.0) |
| [windows-core](https://github.com/microsoft/windows-rs) | 0.62.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-core-0.62.2/license-apache-2.0) |
| [windows-future](https://github.com/microsoft/windows-rs) | 0.2.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-future-0.2.1/license-apache-2.0) |
| [windows-future](https://github.com/microsoft/windows-rs) | 0.3.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-future-0.3.2/license-apache-2.0) |
| [windows-implement](https://github.com/microsoft/windows-rs) | 0.57.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-implement-0.57.0/license-apache-2.0) |
| [windows-implement](https://github.com/microsoft/windows-rs) | 0.60.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-implement-0.60.2/license-apache-2.0) |
| [windows-interface](https://github.com/microsoft/windows-rs) | 0.57.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-interface-0.57.0/license-apache-2.0) |
| [windows-interface](https://github.com/microsoft/windows-rs) | 0.59.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-interface-0.59.3/license-apache-2.0) |
| [windows-link](https://github.com/microsoft/windows-rs) | 0.1.3 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-link-0.1.3/license-apache-2.0) |
| [windows-link](https://github.com/microsoft/windows-rs) | 0.100.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-link-0.100.0/license-apache-2.0) |
| [windows-link](https://github.com/microsoft/windows-rs) | 0.101.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-link-0.101.0/license-apache-2.0) |
| [windows-link](https://github.com/microsoft/windows-rs) | 0.2.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-link-0.2.1/license-apache-2.0) |
| [windows-numerics](https://github.com/microsoft/windows-rs) | 0.2.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-numerics-0.2.0/license-apache-2.0) |
| [windows-numerics](https://github.com/microsoft/windows-rs) | 0.3.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-numerics-0.3.1/license-apache-2.0) |
| [windows-registry](https://github.com/microsoft/windows-rs) | 0.6.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-registry-0.6.1/license-apache-2.0) |
| [windows-result](https://github.com/microsoft/windows-rs) | 0.1.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-result-0.1.2/license-apache-2.0) |
| [windows-result](https://github.com/microsoft/windows-rs) | 0.3.4 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-result-0.3.4/license-apache-2.0) |
| [windows-result](https://github.com/microsoft/windows-rs) | 0.4.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-result-0.4.1/license-apache-2.0) |
| [windows-strings](https://github.com/microsoft/windows-rs) | 0.4.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-strings-0.4.2/license-apache-2.0) |
| [windows-strings](https://github.com/microsoft/windows-rs) | 0.5.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-strings-0.5.1/license-apache-2.0) |
| [windows-sys](https://github.com/microsoft/windows-rs) | 0.101.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-sys-0.101.0/license-apache-2.0) |
| [windows-sys](https://github.com/microsoft/windows-rs) | 0.48.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-sys-0.48.0/license-apache-2.0) |
| [windows-sys](https://github.com/microsoft/windows-rs) | 0.52.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-sys-0.52.0/license-apache-2.0) |
| [windows-sys](https://github.com/microsoft/windows-rs) | 0.61.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-sys-0.61.2/license-apache-2.0) |
| [windows-targets](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-targets-0.48.5/license-apache-2.0) |
| [windows-targets](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-targets-0.52.6/license-apache-2.0) |
| [windows-threading](https://github.com/microsoft/windows-rs) | 0.1.0 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-threading-0.1.0/license-apache-2.0) |
| [windows-threading](https://github.com/microsoft/windows-rs) | 0.2.1 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-threading-0.2.1/license-apache-2.0) |
| [windows-version](https://github.com/microsoft/windows-rs) | 0.1.7 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows-version-0.1.7/license-apache-2.0) |
| [windows_aarch64_gnullvm](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_aarch64_gnullvm-0.48.5/license-apache-2.0) |
| [windows_aarch64_gnullvm](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_aarch64_gnullvm-0.52.6/license-apache-2.0) |
| [windows_aarch64_msvc](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_aarch64_msvc-0.48.5/license-apache-2.0) |
| [windows_aarch64_msvc](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_aarch64_msvc-0.52.6/license-apache-2.0) |
| [windows_i686_gnu](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_i686_gnu-0.48.5/license-apache-2.0) |
| [windows_i686_gnu](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_i686_gnu-0.52.6/license-apache-2.0) |
| [windows_i686_gnullvm](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_i686_gnullvm-0.52.6/license-apache-2.0) |
| [windows_i686_msvc](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_i686_msvc-0.48.5/license-apache-2.0) |
| [windows_i686_msvc](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_i686_msvc-0.52.6/license-apache-2.0) |
| [windows_x86_64_gnu](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_x86_64_gnu-0.48.5/license-apache-2.0) |
| [windows_x86_64_gnu](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_x86_64_gnu-0.52.6/license-apache-2.0) |
| [windows_x86_64_gnullvm](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_x86_64_gnullvm-0.48.5/license-apache-2.0) |
| [windows_x86_64_gnullvm](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_x86_64_gnullvm-0.52.6/license-apache-2.0) |
| [windows_x86_64_msvc](https://github.com/microsoft/windows-rs) | 0.48.5 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_x86_64_msvc-0.48.5/license-apache-2.0) |
| [windows_x86_64_msvc](https://github.com/microsoft/windows-rs) | 0.52.6 | MIT OR Apache-2.0 | [Texts](licenses/rust/windows_x86_64_msvc-0.52.6/license-apache-2.0) |
| [winnow](https://github.com/winnow-rs/winnow) | 0.7.15 | MIT | [Texts](licenses/rust/winnow-0.7.15/LICENSE-MIT) |
| [winnow](https://github.com/winnow-rs/winnow) | 1.0.5 | MIT | [Texts](licenses/rust/winnow-1.0.5/LICENSE-MIT) |
| [winreg](https://github.com/gentoo90/winreg-rs) | 0.56.0 | MIT | [Texts](licenses/rust/winreg-0.56.0/LICENSE) |
| [winresource](https://github.com/BenjaminRi/winresource) | 0.1.34 | MIT | [Texts](licenses/rust/winresource-0.1.34/LICENSE) |
| [wio](https://github.com/retep998/wio-rs) | 0.2.2 | MIT/Apache-2.0 | [Texts](licenses/rust/wio-0.2.2/LICENSE-APACHE) |
| [wit-bindgen](https://github.com/bytecodealliance/wit-bindgen) | 0.57.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | [Texts](licenses/rust/wit-bindgen-0.57.1/LICENSE-APACHE) |
| [writeable](https://github.com/unicode-org/icu4x) | 0.6.4 | Unicode-3.0 | [Texts](licenses/rust/writeable-0.6.4/LICENSE) |
| [x11](https://github.com/AltF02/x11-rs.git) | 2.21.0 | MIT | [Texts](licenses/rust/x11-2.21.0/LICENSE-MIT) |
| [x11rb](https://github.com/psychon/x11rb) | 0.13.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/x11rb-0.13.2/LICENSE-APACHE) |
| [x11rb-protocol](https://github.com/psychon/x11rb) | 0.13.2 | MIT OR Apache-2.0 | [Texts](licenses/rust/x11rb-protocol-0.13.2/LICENSE-APACHE) |
| [xcb](https://github.com/rust-x-bindings/rust-xcb) | 1.7.1 | MIT | [Texts](licenses/rust/xcb-1.7.1/LICENSE) |
| [xcursor](https://github.com/esposm03/xcursor-rs) | 0.3.12 | MIT | [Texts](licenses/rust/xcursor-0.3.12/LICENSE) |
| [xim-ctext](https://github.com/Riey/xim-rs) | 0.3.0 | MIT | [Texts](licenses/upstream/xim-ctext-0.3.0/LICENSE) |
| [xim-parser](https://github.com/Riey/xim-rs) | 0.2.2 | MIT | [Texts](licenses/upstream/xim-parser-0.2.2/LICENSE) |
| [xkbcommon](https://github.com/rust-x-bindings/xkbcommon-rs) | 0.8.0 | MIT | [Texts](licenses/rust/xkbcommon-0.8.0/LICENSE) |
| [xkeysym](https://github.com/notgull/xkeysym) | 0.2.1 | MIT OR Apache-2.0 OR Zlib | [Texts](licenses/rust/xkeysym-0.2.1/LICENSE-APACHE) |
| [xml](https://github.com/kornelski/xml-rs) | 1.4.0 | MIT | [Texts](licenses/rust/xml-1.4.0/LICENSE) |
| [xml-rs](https://github.com/kornelski/xml-rs) | 0.8.29 | MIT | [Texts](licenses/rust/xml-rs-0.8.29/LICENSE) |
| [xmlwriter](https://github.com/RazrFalcon/xmlwriter) | 0.1.0 | MIT | [Texts](licenses/rust/xmlwriter-0.1.0/LICENSE) |
| [y4m](https://github.com/image-rs/y4m.git) | 0.8.0 | MIT | [Texts](licenses/rust/y4m-0.8.0/LICENSE) |
| [yazi](https://github.com/dfrg/yazi) | 0.2.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/yazi-0.2.2/LICENSE-APACHE) |
| [yeslogic-fontconfig-sys](https://github.com/yeslogic/fontconfig-rs) | 6.0.2 | MIT | [Texts](licenses/rust/yeslogic-fontconfig-sys-6.0.2/LICENSE) |
| [yoke](https://github.com/unicode-org/icu4x) | 0.8.4 | Unicode-3.0 | [Texts](licenses/rust/yoke-0.8.4/LICENSE) |
| [yoke-derive](https://github.com/unicode-org/icu4x) | 0.8.4 | Unicode-3.0 | [Texts](licenses/rust/yoke-derive-0.8.4/LICENSE) |
| [zbus](https://github.com/z-galaxy/zbus/) | 5.19.0 | MIT | [Texts](licenses/rust/zbus-5.19.0/LICENSE) |
| [zbus](https://github.com/z-galaxy/zbus/) | 6.8.0 | MIT | [Texts](licenses/rust/zbus-6.8.0/LICENSE) |
| [zbus-lockstep](https://github.com/luukvanderduim/zbus-lockstep) | 0.5.2 | MIT | [Texts](licenses/rust/zbus-lockstep-0.5.2/LICENSE-MIT) |
| [zbus-lockstep-macros](https://github.com/luukvanderduim/zbus-lockstep) | 0.5.2 | MIT | [Texts](licenses/rust/zbus-lockstep-macros-0.5.2/LICENSE-MIT) |
| [zbus_macros](https://github.com/z-galaxy/zbus/) | 5.19.0 | MIT | [Texts](licenses/rust/zbus_macros-5.19.0/LICENSE) |
| [zbus_macros](https://github.com/z-galaxy/zbus/) | 6.8.0 | MIT | [Texts](licenses/rust/zbus_macros-6.8.0/LICENSE) |
| [zbus_names](https://github.com/z-galaxy/zbus/) | 4.3.5 | MIT | [Texts](licenses/rust/zbus_names-4.3.5/LICENSE) |
| [zbus_utils](https://github.com/z-galaxy/zbus/) | 6.2.0 | MIT | [Texts](licenses/rust/zbus_utils-6.2.0/LICENSE) |
| [zbus_xml](https://github.com/z-galaxy/zbus/) | 5.2.1 | MIT | [Texts](licenses/rust/zbus_xml-5.2.1/LICENSE) |
| [zcheapstr](https://github.com/z-galaxy/zcheapstr/) | 1.4.0 | MIT | [Texts](licenses/rust/zcheapstr-1.4.0/LICENSE) |
| [zed-font-kit](https://github.com/servo/font-kit) | 0.14.1-zed | MIT OR Apache-2.0 | [Texts](licenses/rust/zed-font-kit-0.14.1-zed/LICENSE-APACHE) |
| [zed-scap](https://github.com/helmerapp/scap) | 0.0.8-zed | MIT | [Texts](licenses/rust/zed-scap-0.0.8-zed/LICENSE) |
| [zed-xim](https://github.com/Riey/xim-rs) | 0.4.0-zed | MIT | [Texts](licenses/rust/zed-xim-0.4.0-zed/LICENSE) |
| [zeno](https://github.com/dfrg/zeno) | 0.3.3 | Apache-2.0 OR MIT | [Texts](licenses/rust/zeno-0.3.3/LICENSE-APACHE) |
| [zerocopy](https://github.com/google/zerocopy) | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT | [Texts](licenses/rust/zerocopy-0.8.66/LICENSE-APACHE) |
| [zerocopy-derive](https://github.com/google/zerocopy) | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT | [Texts](licenses/rust/zerocopy-derive-0.8.66/LICENSE-APACHE) |
| [zerofrom](https://github.com/unicode-org/icu4x) | 0.1.8 | Unicode-3.0 | [Texts](licenses/rust/zerofrom-0.1.8/LICENSE) |
| [zerofrom-derive](https://github.com/unicode-org/icu4x) | 0.1.8 | Unicode-3.0 | [Texts](licenses/rust/zerofrom-derive-0.1.8/LICENSE) |
| [zeroize](https://github.com/RustCrypto/utils) | 1.9.2 | Apache-2.0 OR MIT | [Texts](licenses/rust/zeroize-1.9.2/LICENSE-APACHE) |
| [zeroize_derive](https://github.com/RustCrypto/utils) | 1.5.0 | Apache-2.0 OR MIT | [Texts](licenses/rust/zeroize_derive-1.5.0/LICENSE-APACHE) |
| [zerotrie](https://github.com/unicode-org/icu4x) | 0.2.5 | Unicode-3.0 | [Texts](licenses/rust/zerotrie-0.2.5/LICENSE) |
| [zerovec](https://github.com/unicode-org/icu4x) | 0.11.9 | Unicode-3.0 | [Texts](licenses/rust/zerovec-0.11.9/LICENSE) |
| [zerovec-derive](https://github.com/unicode-org/icu4x) | 0.11.7 | Unicode-3.0 | [Texts](licenses/rust/zerovec-derive-0.11.7/LICENSE) |
| [zip](https://github.com/zip-rs/zip2) | 9.10.0 | MIT | [Texts](licenses/rust/zip-9.10.0/LICENSE) |
| [zlib-rs](https://github.com/trifectatechfoundation/zlib-rs) | 0.6.10 | Zlib | [Texts](licenses/rust/zlib-rs-0.6.10/LICENSE) |
| [zmij](https://github.com/dtolnay/zmij) | 1.0.23 | MIT | [Texts](licenses/rust/zmij-1.0.23/LICENSE-MIT) |
| [zocket](https://github.com/z-galaxy/zocket) | 0.2.1 | MIT | [Texts](licenses/rust/zocket-0.2.1/LICENSE) |
| [zopfli](https://github.com/zopfli-rs/zopfli) | 0.8.4 | Apache-2.0 | [Texts](licenses/rust/zopfli-0.8.4/COPYING) |
| [zruntime](https://github.com/z-galaxy/zruntime) | 0.2.5 | MIT | [Texts](licenses/rust/zruntime-0.2.5/LICENSE) |
| [zune-core](https://github.com/etemesi254/zune-image) | 0.5.5 | MIT OR Apache-2.0 OR Zlib | [Texts](licenses/rust/zune-core-0.5.5/LICENSE-APACHE) |
| [zune-inflate](https://github.com/etemesi254/zune-image/tree/dev/crates/zune-inflate) | 0.2.55 | MIT OR Apache-2.0 OR Zlib | [Texts](licenses/rust/zune-inflate-0.2.55/LICENSE-APACHE) |
| [zune-jpeg](https://github.com/etemesi254/zune-image/tree/dev/crates/zune-jpeg) | 0.5.17 | MIT OR Apache-2.0 OR Zlib | [Texts](licenses/rust/zune-jpeg-0.5.17/LICENSE-APACHE) |
| [zvariant](https://github.com/z-galaxy/zbus/) | 5.15.1 | MIT | [Texts](licenses/rust/zvariant-5.15.1/LICENSE) |
| [zvariant_derive](https://github.com/z-galaxy/zbus/) | 5.15.1 | MIT | [Texts](licenses/rust/zvariant_derive-5.15.1/LICENSE) |
| [zvariant_utils](https://github.com/z-galaxy/zbus/) | 4.2.0 | MIT | [Texts](licenses/rust/zvariant_utils-4.2.0/LICENSE) |

</details>

The machine-readable inventory, including every copied notice and its SHA-256,
is [licenses/rust-dependencies.json](licenses/rust-dependencies.json).
Run `python3 scripts/credits.py --write` after changing dependencies; CI runs
`python3 scripts/credits.py --check` and rejects stale credits or altered notices.

## GitHub Actions used by CI and releases

The workflow files pin these build tools to immutable revisions.
Their original repositories provide their source, license, and attribution.

| Action | Pinned source |
| --- | --- |
| `Swatinem/rust-cache` | [d1527c8f67ef](https://github.com/Swatinem/rust-cache/tree/d1527c8f67ef9af357290475d4af4b0fab8f12e0) |
| `actions/attest` | [1e69f48acb82](https://github.com/actions/attest/tree/1e69f48acb82d1966a394da916b4c1698aa569d6) |
| `actions/cache` | [55cc8345863c](https://github.com/actions/cache/tree/55cc8345863c7cc4c66a329aec7e433d2d1c52a9) |
| `actions/cache/restore` | [55cc8345863c](https://github.com/actions/cache/tree/55cc8345863c7cc4c66a329aec7e433d2d1c52a9/restore) |
| `actions/cache/save` | [55cc8345863c](https://github.com/actions/cache/tree/55cc8345863c7cc4c66a329aec7e433d2d1c52a9/save) |
| `actions/checkout` | [3d3c42e5aac5](https://github.com/actions/checkout/tree/3d3c42e5aac5ba805825da76410c181273ba90b1) |
| `actions/dependency-review-action` | [bbc44d14a204](https://github.com/actions/dependency-review-action/tree/bbc44d14a204704ccc493733616cd1e93a0321ec) |
| `actions/download-artifact` | [9000827ccba6](https://github.com/actions/download-artifact/tree/9000827ccba6bdab643e8b6fd33ac0654aef8333) |
| `actions/setup-dotnet` | [0f4a354dd554](https://github.com/actions/setup-dotnet/tree/0f4a354dd5547a28c70b7853dbd95d5b67886e73) |
| `actions/setup-java` | [d1374f8ac744](https://github.com/actions/setup-java/tree/d1374f8ac74474200d16ef8ecee22c7ae7a51880) |
| `actions/setup-python` | [6d4fd22b2046](https://github.com/actions/setup-python/tree/6d4fd22b20465ccc0f7354476588e8df7c9ca0e0) |
| `actions/upload-artifact` | [cf430e030ddb](https://github.com/actions/upload-artifact/tree/cf430e030ddbb5b0abf93d22962f4752f3646cd9) |
| `gradle/actions/setup-gradle` | [e8fca55a592a](https://github.com/gradle/actions/tree/e8fca55a592a1b6a1217db26eec54c8faaf5aceb/setup-gradle) |
| `reactivecircus/android-emulator-runner` | [a421e4385516](https://github.com/reactivecircus/android-emulator-runner/tree/a421e43855164a8197daf9d8d40fe71c6996bb0d) |

## Complete Android dependency inventory

The locked runtime and test graphs resolve **196 Android components**.
A `runtime` row is part of the release classpath; `tests` marks a test-only component.
POM license declarations and embedded JAR/AAR notices are preserved under `licenses/android/`.

<details>
<summary>All resolved Android packages and their licenses</summary>

| Package | Version | Declared licenses | Scope |
| --- | --- | --- | --- |
| `androidx.activity:activity` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.activity:activity-compose` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.activity:activity-ktx` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.annotation:annotation` | 1.11.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.annotation:annotation-experimental` | 1.4.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.annotation:annotation-jvm` | 1.11.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.appcompat:appcompat-resources` | 1.7.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.arch.core:core-common` | 2.2.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.arch.core:core-runtime` | 2.2.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.autofill:autofill` | 1.0.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.collection:collection` | 1.6.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.collection:collection-jvm` | 1.6.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.collection:collection-ktx` | 1.6.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose:compose-bom` | 2026.12.00 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.animation:animation` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.animation:animation-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.animation:animation-core` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.animation:animation-core-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.foundation:foundation` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.foundation:foundation-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.foundation:foundation-layout` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.foundation:foundation-layout-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material:material-icons-core` | 1.7.8 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material:material-icons-core-android` | 1.7.8 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material:material-ripple` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material:material-ripple-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material3:material3` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material3:material3-android` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material3:material3-ripple` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.material3:material3-ripple-android` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime-annotation` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime-annotation-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime-retain` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime-retain-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime-saveable` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.runtime:runtime-saveable-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-geometry` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-geometry-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-graphics` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-graphics-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-test` | 1.13.1 | The Apache Software License, Version 2.0 | tests |
| `androidx.compose.ui:ui-test-android` | 1.13.1 | The Apache Software License, Version 2.0 | tests |
| `androidx.compose.ui:ui-test-junit4` | 1.13.1 | The Apache Software License, Version 2.0 | tests |
| `androidx.compose.ui:ui-test-junit4-android` | 1.13.1 | The Apache Software License, Version 2.0 | tests |
| `androidx.compose.ui:ui-text` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-text-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-unit` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-unit-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-util` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.compose.ui:ui-util-android` | 1.13.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.concurrent:concurrent-futures` | 1.2.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.concurrent:concurrent-futures-ktx` | 1.2.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.core:core` | 1.19.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.core:core-ktx` | 1.19.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.core:core-viewtree` | 1.0.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.customview:customview` | 1.0.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.customview:customview-poolingcontainer` | 1.0.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.emoji2:emoji2` | 1.7.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.exifinterface:exifinterface` | 1.4.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.graphics:graphics-path` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.graphics:graphics-shapes` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.graphics:graphics-shapes-android` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.interpolator:interpolator` | 1.0.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-common` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-common-java8` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-common-jvm` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-livedata-core` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-process` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-runtime` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-runtime-android` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-runtime-compose` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-runtime-compose-android` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-runtime-ktx` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-runtime-ktx-android` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-service` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-viewmodel` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-viewmodel-android` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-viewmodel-ktx` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-viewmodel-savedstate` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.lifecycle:lifecycle-viewmodel-savedstate-android` | 2.11.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media:media` | 1.7.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-common` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-container` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-database` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-datasource` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-datasource-okhttp` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-decoder` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-effect` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-exoplayer` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-exoplayer-hls` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-extractor` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-session` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.media3:media3-ui` | 1.11.2 | The Apache Software License, Version 2.0 | runtime |
| `androidx.navigationevent:navigationevent` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.navigationevent:navigationevent-android` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.navigationevent:navigationevent-compose` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.navigationevent:navigationevent-compose-android` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.profileinstaller:profileinstaller` | 1.4.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.recyclerview:recyclerview` | 1.3.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.savedstate:savedstate` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.savedstate:savedstate-android` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.savedstate:savedstate-compose` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.savedstate:savedstate-compose-android` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.savedstate:savedstate-ktx` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.startup:startup-runtime` | 1.2.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.test:core` | 1.7.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.test:monitor` | 1.8.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.test:runner` | 1.7.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.test.espresso:espresso-core` | 3.7.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.test.espresso:espresso-idling-resource` | 3.7.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.test.ext:junit` | 1.3.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.test.services:storage` | 1.6.0 | The Apache Software License, Version 2.0 | tests |
| `androidx.tracing:tracing` | 1.2.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.vectordrawable:vectordrawable` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.vectordrawable:vectordrawable-animated` | 1.1.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.versionedparcelable:versionedparcelable` | 1.1.1 | The Apache Software License, Version 2.0 | runtime |
| `androidx.window:window` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.window:window-core` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `androidx.window:window-core-android` | 1.5.0 | The Apache Software License, Version 2.0 | runtime |
| `com.google.accompanist:accompanist-drawablepainter` | 0.37.3 | The Apache Software License, Version 2.0 | runtime |
| `com.google.code.findbugs:jsr305` | 3.0.2 | The Apache Software License, Version 2.0 | tests |
| `com.google.errorprone:error_prone_annotations` | 2.52.0 | Apache 2.0 | runtime |
| `com.google.guava:failureaccess` | 1.0.3 | Apache License, Version 2.0 | runtime |
| `com.google.guava:guava` | 33.8.0-android | Apache License, Version 2.0 | runtime |
| `com.google.guava:listenablefuture` | 9999.0-empty-to-avoid-conflict-with-guava | The Apache Software License, Version 2.0 | runtime |
| `com.google.j2objc:j2objc-annotations` | 3.1 | Apache License, Version 2.0 | runtime |
| `com.google.zxing:core` | 3.6.0 | The Apache Software License, Version 2.0 | runtime |
| `com.squareup.okhttp3:okhttp` | 5.5.1 | The Apache Software License, Version 2.0 | runtime |
| `com.squareup.okhttp3:okhttp-android` | 5.5.1 | The Apache Software License, Version 2.0 | runtime |
| `com.squareup.okio:okio` | 3.18.2 | The Apache Software License, Version 2.0 | runtime |
| `com.squareup.okio:okio-jvm` | 3.18.2 | The Apache Software License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-android` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-compose` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-compose-android` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-compose-core` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-compose-core-android` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-core` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-core-android` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-network-core` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-network-core-android` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-network-okhttp` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `io.coil-kt.coil3:coil-network-okhttp-android` | 3.7.0 | The Apache License, Version 2.0 | runtime |
| `javax.inject:javax.inject` | 1 | Apache-2.0 | tests |
| `junit:junit` | 4.13.2 | Eclipse Public License 1.0 | tests |
| `net.java.dev.jna:jna` | 5.19.1 | LGPL-2.1-or-later; Apache-2.0 | runtime |
| `org.hamcrest:hamcrest-core` | 1.3 | New BSD License | tests |
| `org.hamcrest:hamcrest-library` | 1.3 | New BSD License | tests |
| `org.jetbrains:annotations` | 23.0.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.androidx.lifecycle:lifecycle-common` | 2.9.6 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.androidx.lifecycle:lifecycle-runtime` | 2.9.6 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.androidx.lifecycle:lifecycle-runtime-compose` | 2.9.6 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.androidx.savedstate:savedstate` | 1.3.6 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.androidx.savedstate:savedstate-compose` | 1.3.6 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.animation:animation` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.animation:animation-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.animation:animation-core` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.animation:animation-core-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.foundation:foundation` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.foundation:foundation-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.foundation:foundation-layout` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.foundation:foundation-layout-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.runtime:runtime` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.runtime:runtime-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.runtime:runtime-saveable` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.runtime:runtime-saveable-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-geometry` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-geometry-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-graphics` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-graphics-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-text` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-text-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-unit` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-unit-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-util` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.compose.ui:ui-util-android` | 1.13.0 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.kotlin:kotlin-stdlib` | 2.5.0 | Apache-2.0 | runtime |
| `org.jetbrains.kotlin:kotlin-stdlib-common` | 2.5.0 | Apache-2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-coroutines-android` | 1.11.0 | Apache-2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-coroutines-bom` | 1.11.0 | Apache-2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-coroutines-core` | 1.11.0 | Apache-2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-coroutines-core-jvm` | 1.11.0 | Apache-2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-coroutines-guava` | 1.11.0 | Apache-2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-coroutines-test` | 1.11.0 | Apache-2.0 | tests |
| `org.jetbrains.kotlinx:kotlinx-coroutines-test-jvm` | 1.11.0 | Apache-2.0 | tests |
| `org.jetbrains.kotlinx:kotlinx-serialization-bom` | 1.7.3 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-serialization-core` | 1.7.3 | The Apache Software License, Version 2.0 | runtime |
| `org.jetbrains.kotlinx:kotlinx-serialization-core-jvm` | 1.7.3 | The Apache Software License, Version 2.0 | runtime |
| `org.jspecify:jspecify` | 1.0.1 | The Apache License, Version 2.0 | runtime |
| `org.rustls:rustls-platform-verifier` | 0.2.0 | MIT; Apache-2.0 | runtime |

</details>

Refresh with `python3 scripts/android-credits.py --write --write-locks`, then
`python3 scripts/credits.py --write`. Android CI independently resolves the locked
graph and verifies the notices with `python3 scripts/android-credits.py --check`.

## Apple media framework inputs

The pinned MPVKit iOS product resolves these binary framework archives. Their
checksums and immutable build-recipe revisions are recorded in
[licenses/apple/dependencies.json](licenses/apple/dependencies.json). This record
does not certify a complete corresponding-source bundle for the prebuilt frameworks.
**GitHub Releases currently publish desktop and Android artifacts; Apple targets are
built and tested in CI, with public Apple binary distribution deferred until the
framework source and relink inputs have been verified.**

| Framework | Upstream build release | Build source |
| --- | --- | --- |
| Libcrypto | 3.3.5 | [Pinned recipe](https://github.com/mpvkit/openssl-build/tree/5634c15217b3a457f55923e5aa62c8c0f891c8d8) |
| Libssl | 3.3.5 | [Pinned recipe](https://github.com/mpvkit/openssl-build/tree/5634c15217b3a457f55923e5aa62c8c0f891c8d8) |
| gmp | 3.8.11 | [Pinned recipe](https://github.com/mpvkit/gnutls-build/tree/e766d4e9a38b8360fc8bb61a523e7ab71b1c2303) |
| nettle | 3.8.11 | [Pinned recipe](https://github.com/mpvkit/gnutls-build/tree/e766d4e9a38b8360fc8bb61a523e7ab71b1c2303) |
| hogweed | 3.8.11 | [Pinned recipe](https://github.com/mpvkit/gnutls-build/tree/e766d4e9a38b8360fc8bb61a523e7ab71b1c2303) |
| gnutls | 3.8.11 | [Pinned recipe](https://github.com/mpvkit/gnutls-build/tree/e766d4e9a38b8360fc8bb61a523e7ab71b1c2303) |
| Libunibreak | 0.17.5 | [Pinned recipe](https://github.com/mpvkit/libass-build/tree/e08eb5bb3be5137e845f781dc9477d1843f23261) |
| Libfreetype | 0.17.5 | [Pinned recipe](https://github.com/mpvkit/libass-build/tree/e08eb5bb3be5137e845f781dc9477d1843f23261) |
| Libfribidi | 0.17.5 | [Pinned recipe](https://github.com/mpvkit/libass-build/tree/e08eb5bb3be5137e845f781dc9477d1843f23261) |
| Libharfbuzz | 0.17.5 | [Pinned recipe](https://github.com/mpvkit/libass-build/tree/e08eb5bb3be5137e845f781dc9477d1843f23261) |
| Libass | 0.17.5 | [Pinned recipe](https://github.com/mpvkit/libass-build/tree/e08eb5bb3be5137e845f781dc9477d1843f23261) |
| Libbluray | 1.4.0 | [Pinned recipe](https://github.com/mpvkit/libbluray-build/tree/a25a5f013ac647a168716e26b0d4e03dae35b070) |
| Libuavs3d | 1.2.1-fix | [Pinned recipe](https://github.com/mpvkit/libuavs3d-build/tree/bfb5c5a79de03711af8407a040baefe38a74d9b9) |
| Libdovi | 3.3.2 | [Pinned recipe](https://github.com/mpvkit/libdovi-build/tree/c08af75cb3e8e8fe93f123c5dd81085fbc7ddb9e) |
| MoltenVK | 1.4.2 | [Pinned recipe](https://github.com/mpvkit/moltenvk-build/tree/e28ea272b73573ef02d256c8abd067f47d925103) |
| Libshaderc_combined | 2025.5.0 | [Pinned recipe](https://github.com/mpvkit/libshaderc-build/tree/ed375d782f39ea47d218bbf6bd4ef8ab9081a9d8) |
| lcms2 | 2.17.0 | [Pinned recipe](https://github.com/mpvkit/lcms2-build/tree/9ffcc2ea5588d9f9bc32ed9350d2a6f7394a19c8) |
| Libplacebo | 7.387.0 | [Pinned recipe](https://github.com/mpvkit/libplacebo-build/tree/2f22551f61c57ec117b020c545127739939c5f6b) |
| Libdav1d | 1.5.3 | [Pinned recipe](https://github.com/mpvkit/libdav1d-build/tree/d8e86b1c168a8b142e3d2f4787ad8d3b67255cf8) |
| Libavcodec | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
| Libavdevice | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
| Libavformat | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
| Libavfilter | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
| Libavutil | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
| Libswresample | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
| Libswscale | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
| Libuchardet | 0.0.8 | [Pinned recipe](https://github.com/mpvkit/libuchardet-build/tree/e6e7f8bf87f35b8919cc32b51575843402aeb479) |
| Libmpv | 1.1.1 | [Pinned recipe](https://github.com/mpvkit/MPVKit/tree/a92e5605ec66108cb9d11ec8e5d9165feba0b255) |
