# CI coverage

Cinlum uses standard GitHub-hosted runners and explicit operating-system labels. The complete gate runs on pull requests, pushes to main, manual CI runs, scheduled nightlies, and stable releases against the exact selected source commit. Manual nightly releases can select operating systems; those runs require the corresponding platform jobs and all shared checks.

| Job | Platforms / tools | What it verifies |
| --- | --- | --- |
| Source quality | Ubuntu, pinned Rust, Python | Rustfmt, synchronized versions, dependency credits, packaging/release helper tests, workflow syntax |
| Desktop | Linux x64/ARM64; Windows x64; macOS Apple silicon/Intel | Locked workspace tests, strict Clippy, production build, package resources/licenses, debug-bridge exclusion |
| Desktop media | macOS ARM and Linux x64, mpv/FFmpeg | Generated video/audio/subtitle fixtures, decode/resize, media transitions, resume state, and audio-stop lifetime without personal media |
| iOS simulator | iPhone and iPad on ARM macOS | Native SwiftUI first-launch/provider-form tests with XCTest |
| tvOS simulator | Apple TV on ARM macOS | Native navigation tests with XCTest |
| Apple devices | iOS and tvOS ARM64 | Unsigned device-architecture compilation |
| Android host/build | Linux, JDK 17, SDK 36, NDK 28 | JNI/JVM tests, debug/release lint, both release ABIs, resolved dependency-credit consistency |
| Android emulator | API 26 and API 36, x86_64 | Installed-app UI and native SQLite persistence tests |
| Dependency security | RustSec, OSV, GitHub dependency review | Cargo and resolved Android Maven vulnerabilities, plus pull-request dependency changes |
| Secret scan | Gitleaks | Accidental credentials in the public Git history |

An aggregate **All supported platforms passed** check fails if a required job fails, is cancelled, or does not run. Simulator/JUnit helpers additionally reject zero-test results. A compile-only job is labeled as such.

For a partial nightly, the aggregate verifies the selected CI scope and requires unselected jobs to be skipped. macOS selects Apple silicon and Intel desktop checks plus macOS playback tests; Linux selects x64 and ARM64 plus Linux playback tests. Windows selects its x64 desktop checks, and Android selects its build/lint/unit and emulator jobs. Apple mobile simulator and unsigned device checks run when the full platform set is selected. Shared source, version, dependency and security checks remain required for every selection.

## Evidence and isolation

Native Apple tests create a new simulator and remove only that simulator when finished. Result bundles, logs, JUnit reports, and desktop archives use unique job artifact names with seven-day retention.

Tests use temporary databases, generated fixtures, and local mock services. They do not use a maintainer's personal media-server accounts. Four opt-in desktop media tests are explicitly executed by the media job with a null audio sink. The real-server integration diagnostic stays separate; its ignored status is visible rather than represented as coverage.

No hosted runner tests a physical iPhone, hardware HDR behavior, every codec/file combination, or an app store installation. Those require separate device/media validation.

## Toolchain and dependency policy

Rust is pinned in rust-toolchain.toml. Cargo uses Cargo.lock with --locked. Android uses its checked-in wrapper, pinned SDK/NDK settings, and committed Gradle dependency locks. Apple package references use immutable revisions. Action references use full commit SHAs.

Known vulnerable dependencies fail the Rust or Android advisory audit. The Android audit sends only the exact public Maven package coordinates and versions in `licenses/android-dependencies.json` to the [OSV API](https://google.github.io/osv.dev/post-v1-querybatch/). It covers release and test dependencies. The Android build independently resolves Gradle's locked graph and rejects inventory drift, so changing a dependency requires updating its credits and security inventory together. API errors, incomplete results, and invalid responses fail the audit after bounded retries.

Archived upstream POMs are stored as SHA-256-named `.txt` provenance documents under `licenses/android/poms/`, with their original bytes and filenames recorded in the inventory. They are not independent build manifests; the resolved Gradle inventory supplies the versions checked for Android vulnerabilities.

Windows packaging checks archive paths against extraction into Downloads with a 20-character account name and the usual outer directory named after the ZIP. A regression test packages the complete notice bundle with the maximum supported build number. Deeper custom destinations may still require an extractor with long-path support.

Unmaintained Rust-package advisories remain visible separately from vulnerability failures. Changes should be reviewed upstream and tracked without silently suppressing the advisory. The security workflow also runs weekly so new advisories are checked against the existing locked dependencies.

The secret scanner's only initial exception is an exact deterministic SHA-256 cache-key fixture. It does not exclude application source or broad categories of credentials.

## Privileges

Pull-request jobs use contents:read and do not receive release signing secrets. The workflows do not use pull_request_target to execute contributor code. Only the final release publication job can create tags/releases and request artifact attestations. Android signing secrets are restricted to release builds from reviewed main history. Scheduled runs can publish nightlies; stable promotion always requires manual dispatch.

CI does not deploy cinlum.com or publish a release on push. The separate Release workflow checks every 30 minutes for a main commit without an all-platform nightly, requiring a six-hour gap from the latest nightly publication; PAUSE_NIGHTLY=true pauses those scheduled releases. Scheduled nightlies select all platforms. A partial manual nightly does not prevent a later full nightly at the same commit once the interval passes.

Stable rebuilds the exact source commit of the published nightly selected by a maintainer and always runs the complete gate and publishes the full download set. The manifest and notes retain the source nightly's original platform scope. Source archives, checksums, manifests, and attestations remain required for every release.

Release-helper tests cover source and platform selection, complete and partial artifact sets, stable promotion, schedule limits, global version/build ordering, candidate validation, source archives, and contributor-aware notes. Nightly changelog baselines must cover all selected platforms so a partial nightly does not hide changes from later full-platform notes.
