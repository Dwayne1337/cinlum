# CI coverage

Cinlum uses standard GitHub-hosted runners and explicit operating-system labels. Merging a PR does not start another CI run on main. The complete gate runs on manual CI runs, scheduled nightlies, and stable releases against the exact selected source commit. Manual nightly releases can select operating systems; those runs require the corresponding platform jobs and all shared checks.

Pull requests always run source quality (including the Python automation tests and workflow lint) and security. A short planning job resolves the selected source's exact Rust toolchain. Platform jobs start alongside quality once planning succeeds. The [PR selector](../scripts/pr_platforms.py) checks the complete merge diff against the base, including both sides of renames.

- Markdown under docs, the README, contributing and security guides, the remote build manifest, release notes tooling and explicitly listed PR metadata and triage files need only the shared checks. Download site changes also run the separate site workflow. Mixed changes retain all checks selected by the native files.
- Desktop source, Rust tests and `scripts/tests/desktop_*.py` select Linux x64, Windows x64 and macOS Apple silicon. These jobs run workspace tests and Clippy on the CI profile. Linux and macOS also execute real playback tests. The Python desktop drivers select this scope but require a separate interactive debug-bridge run.
- Apple app and home-loading changes select all three simulator jobs, including iPhone, iPad, Apple TV, the optimized Swift host check and AppKit icon tests. Changes to the Apple build runner, XcodeGen installer or codec builder also require unsigned iOS and tvOS device compiles. The shared XCTest and JUnit results checker selects Apple simulator and Android jobs.
- Android changes, including Java/Gradle action pin updates and accompanying credits, select host unit tests, debug lint, resolved dependency verification and both Android 13 (API 33) and Android 16 (API 36) emulators.
- Mixed app changes select the union of those checks. Shared core source and tests select all three app families at this PR coverage level.

**Request full coverage** by applying the `full-ci` label before a push or reopening the PR. CI reads labels on open, synchronize and reopen. A label edit by itself does not start or supersede a required check. The managed label catalog syncs on main. Unrecognized paths, shared build tooling, Cargo manifests and lockfiles, standalone credits, empty diffs and failed comparisons also select the complete gate. Only PR events can use the reduced checks.

Desktop bundle checks run alongside tests on separate runners with a dedicated release-profile cache. macOS installs playback tools during workspace checks. The complete gate adds desktop Linux ARM64, production packaging and archive checks for all four desktop targets, unsigned Apple device builds, Android release lint and both release ABIs. When a PR uses the smaller matrix, the next scheduled nightly may be the first run to exercise these checks. Use full coverage before merging changes sensitive to architecture, optimization or packaging.

| Job | Platforms / tools | What it verifies |
| --- | --- | --- |
| Source quality | Ubuntu, pinned Rust, Python | Rustfmt, synchronized versions, dependency credits, packaging/release helper tests, workflow syntax |
| Desktop | Linux x64/ARM64; Windows x64; macOS Apple silicon | Locked workspace tests, strict Clippy, production build, package resources/licenses, debug-bridge exclusion |
| Windows playback | Windows x64, pinned installer libmpv DLL | Independent rewind and forward limits, live changes on active and queued players, and seeking with generated PCM audio |
| Desktop media | macOS ARM and Linux x64, mpv/FFmpeg | Generated video/audio/subtitle fixtures, decode/resize, media transitions, resume state, and audio-stop lifetime without personal media |
| iOS simulator | iPhone and iPad on ARM macOS | Native SwiftUI first-launch/provider-form tests with XCTest |
| tvOS simulator | Apple TV on ARM macOS | Native navigation tests with XCTest |
| Apple devices | iOS and tvOS ARM64 | Unsigned device-architecture compilation |
| Android host/build | Linux, JDK 17, SDK 37.1, NDK 28 | JNI/JVM tests, debug/release lint, both release ABIs, resolved dependency-credit consistency |
| Android emulator | API 33 and API 36, x86_64 | Installed-app UI and native SQLite persistence tests |
| Dependency security | RustSec, OSV, GitHub dependency review | Cargo and resolved Android Maven vulnerabilities, plus pull-request dependency changes |
| Secret scan | Gitleaks | Accidental credentials in the public Git history |

An aggregate **All supported platforms passed** check fails if a required job fails, is cancelled, or does not run. Simulator/JUnit helpers additionally reject zero-test results. A compile-only job is labeled as such.

For a partial nightly, the aggregate verifies the selected CI scope and requires unselected jobs to be skipped. macOS selects Apple silicon desktop checks plus macOS playback tests; Linux selects x64 and ARM64 plus Linux playback tests. Windows selects its x64 desktop checks, and Android selects its build/lint/unit and emulator jobs. Apple mobile simulator and unsigned device checks run when the full platform set is selected. Shared source, version, dependency and security checks remain required for every selection.

## Runner and cache usage

New PR updates supersede earlier runs for the same PR. Manual dispatches, reruns and release calls use their own run IDs so they can finish independently.

Full CI starts five macOS jobs in parallel for desktop tests, desktop packaging, the iOS simulator build, Apple TV tests and the unsigned device builds. Once the iOS build finishes, two separate Mac jobs run the iPhone and iPad suites. Overlapping workflows can still queue. Linux x64 and Apple silicon desktop jobs run playback checks in the tested workspace and retain separate media evidence.

Platform jobs restore Rust dependencies on every run. Successful jobs save these caches during manual CI on main and scheduled nightly checks of the same main revision. Release packaging reads the corresponding CI entries and rebuilds stamped application artifacts. Only main CI builds can write Gradle caches. Among emulator jobs, only API 36 writes the shared cache. Both Android emulator jobs assemble the app and test APKs before starting the emulator to keep native compilation and dexing out of the device session. They build the same x86_64 Rust target, so API 36 writes the shared entry.

Apple jobs share a Swift package cache keyed by architecture, Xcode, SDKs and the pinned project and generator inputs. The XcodeGen release archive is checked against a fixed SHA-256 before extraction and the executable version is checked on every use. The simulator and device codec caches hold only four link inputs and their hashes. Reuse requires matching build settings, FFmpeg revision, script and selected MPVKit binary contents. The same manual and scheduled checks populate these caches and the pinned actionlint cache. Cache misses rebuild or fetch the verified inputs.

The RustSec job caches only its pinned executable by runner, architecture, toolchain and tool version. It verifies the executable version and checks the lockfile against current advisories on every run.

## Evidence and isolation

UniFFI reads the target archive directly. The tvOS job runs the optimized macOS host check alongside Xcode after binding generation. Only this check needs the host library. Both results are required.

While Rust compiles the iOS library, a second process resolves pinned Swift packages and builds the host UniFFI generator with one Cargo job. Once both processes succeed, CI generates the Swift bindings and rebuilds the Xcode project for a generic ARM64 simulator. The Release build skips the editor index store. It archives the executable products and exactly one test specification, preserving file modes and symbolic links. Independent iPhone and iPad jobs download the same artifact by ID and require a matching digest, source commit, Xcode, SDK and Rust version. Each test job starts its isolated simulator during archive and toolchain verification. Xcode can initialize its test session while the simulator finishes booting. CI requires successful boot confirmation and passing XCTest results for each family, as well as a successful build. Older release sources without the archive helper build each family independently.

A simulator boot timeout (exit 60) gets one retry on a fresh device. Other boot errors fail immediately. Each family runs the shared test specification with `test-without-building`, with its own simulator, XCTest summary and result bundle. If Xcode exits with status 65 and the XCTest summary reports only an iOS app launch timeout, CI runs the same test specification once more on a fresh simulator of the same family. Both attempts retain their logs, summaries and result bundles. Assertion failures, crashes and empty test results fail the job without a retry. Simulator optimization and scheme coverage settings remain unchanged.

Native Apple tests create a new simulator and remove only that simulator when finished. Result bundles, logs, JUnit reports, and desktop archives use unique job artifact names with seven-day retention.

Tests use temporary databases, generated fixtures, and local mock services. They do not use a maintainer's personal media-server accounts. The playback checks use the workspace feature set and explicitly select the Cinlum binary so Cargo can reuse the test harness. Windows runs three buffer tests with the installer DLL. Linux x64 and Apple silicon run the broader media suite. The real-server integration diagnostic stays separate; its ignored status is visible rather than represented as coverage.

No hosted runner tests a physical iPhone, hardware HDR behavior, every codec/file combination, or an app store installation. Those require separate device/media validation.

## Toolchain and dependency policy

Rust is pinned in rust-toolchain.toml. Cargo uses Cargo.lock with --locked. Android uses its checked-in wrapper, pinned SDK/NDK settings, and committed Gradle dependency locks. Apple package references use immutable revisions. Action references use full commit SHAs.

Known vulnerable dependencies fail the Rust or Android advisory audit. The Android audit sends only the exact public Maven package coordinates and versions in `licenses/android-dependencies.json` to the [OSV API](https://google.github.io/osv.dev/post-v1-querybatch/). It covers release and test dependencies. The Android build independently resolves Gradle's locked graph and rejects inventory drift, so changing a dependency requires updating its credits and security inventory together. API errors, incomplete results, and invalid responses fail the audit after bounded retries.

Archived upstream POMs are stored as SHA-256-named `.txt` provenance documents under `licenses/android/poms/`, with their original bytes and filenames recorded in the inventory. They are not independent build manifests; the resolved Gradle inventory supplies the versions checked for Android vulnerabilities.

Windows packaging checks archive paths against extraction into Downloads with a 20-character account name and the usual outer directory named after the ZIP. The ZIP contains a fixed `Cinlum/` directory. A regression test packages the complete notice bundle at the maximum supported version and build number. Deeper custom destinations may still require an extractor with long-path support.

Unmaintained Rust-package advisories remain visible separately from vulnerability failures. Changes should be reviewed upstream and tracked without silently suppressing the advisory. The security workflow also runs weekly so new advisories are checked against the existing locked dependencies.

Dependency review also reports upstream OpenSSF Scorecard results below 3. Those
are dependency-project maintenance/security-practice signals, separate from the
moderate-or-higher vulnerability gate, which covers runtime, development, and
unknown scopes. See [dependency health](dependency-health.md) for the initial
review findings, exact warning accounting, license evidence, and maintained
replacement follow-ups. The workflow retains the Scorecard warnings and full
dependency-review summary.

Dependabot checks Cargo, GitHub Actions, and Android Gradle weekly. A separate
Android dependency-graph workflow submits the committed, verified Maven
inventory only after successful CI on the current main commit. It never submits
an unreviewed PR graph. The [triage guide](TRIAGE.md#dependency-updates) explains
the required repository settings, credit refreshes, and ecosystem limits.

The secret scanner's only initial exception is an exact deterministic SHA-256 cache-key fixture. It does not exclude application source or broad categories of credentials.

## Privileges

Application pull-request jobs use contents:read and do not receive release signing secrets. The **PR metadata event** workflow has no token permissions. Its run request triggers separate [label workflows](TRIAGE.md#automation-boundary-and-activation) on the default branch to manage size, Vouch and takeover labels. They treat PR Git objects and API fields as data and never execute contributor code. The trust list is read at the trusted default-branch revision, so a PR cannot vouch for itself. Metadata labels grant no CI, secret, signing, or merge privileges. The Android dependency-graph job has isolated contents:write permission for snapshot submission from verified main. Only the final release publication job creates release tags/releases and requests artifact attestations. Android signing secrets are restricted to release builds from reviewed main history. Scheduled runs can publish nightlies; stable promotion always requires manual dispatch.

CI does not deploy cinlum.com or publish a release on push. The separate Release workflow checks every 30 minutes for a main commit without an all-platform nightly, requiring a six-hour gap from the latest nightly publication; PAUSE_NIGHTLY=true pauses those scheduled releases. Scheduled nightlies select all platforms. A partial manual nightly does not prevent a later full nightly at the same commit once the interval passes.

Release runs its own selected-source gate even after a successful PR run. The gate supplies the pinned Rust toolchain to packaging and runs current advisory checks against the selected commit. Stable rebuilds the exact source commit of the published nightly selected by a maintainer and always runs the complete gate and publishes the full download set. The manifest and notes retain the source nightly's original platform scope. Source archives, checksums, manifests, and attestations remain required for every release.

Release-helper tests cover source and platform selection, complete and partial artifact sets, stable promotion, schedule limits, global version/build ordering, candidate validation, source archives, and contributor-aware notes. Nightly changelog baselines must cover all selected platforms so a partial nightly does not hide changes from later full-platform notes.
