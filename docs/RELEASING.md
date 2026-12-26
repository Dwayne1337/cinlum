# Releasing Cinlum

Cinlum follows a nightly-to-stable release process. Pull requests merge into **main**; a nightly captures one exact commit. After testing that nightly, a maintainer promotes its source commit to stable. Later PRs do not enter that stable release. There is no separate nightly development branch.

## Channels and versions

| Channel | Source | Tag example | GitHub release |
| --- | --- | --- | --- |
| Nightly | Frozen main commit | v1.0.0-nightly.20261212.101 | Prerelease; never Latest |
| Stable | Exact source commit from a tested published nightly | v1.0.0 | Stable; becomes Latest when published |

VERSION contains the reviewed numeric development base. Before the first stable release, nightlies preview that version. Once it has shipped, the next nightly automatically previews the next patch after the highest published stable version. For example, publishing 1.0.0 moves subsequent nightlies to 1.0.1-nightly.* even if main's VERSION still says 1.0.0. Stable promotion uses the selected nightly's numeric base, so tested 1.0.1-nightly.* becomes 1.0.1.

For a planned minor or major release, update VERSION and its mirrors in a reviewed PR before building the nightly:

~~~bash
python3 scripts/version.py set 1.1.0
python3 scripts/version.py check
~~~

The helper synchronizes Cargo, Cargo.lock, Android, Apple targets, and the macOS bundle. CI rejects drift.

Release runs stamp a disposable checkout, including VERSION and every platform mirror. A nightly stamp adds its UTC date and unique run/build number to the Cargo and Android display versions. Apple marketing versions remain numeric. The tagged source commit stays unchanged; the matching source archive includes these deliberate version-stamp changes and verifies their consistency. Release workflows never push version bumps or other changes to main.

The build number is the workflow run number multiplied by 100 plus the attempt that prepares the candidate. Rerunning only failed jobs reuses that frozen candidate and build number; rerunning preparation selects a new one. Attempts 100 and above are refused. Build numbers increase across all releases, including nightlies without Android, so a later Android build can keep its upgrade code increasing.

Each channel and the shared publication lock use [GitHub’s maximum queue](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency). Up to 100 pending runs or jobs can wait per group before further arrivals are canceled. Publication is serialized across both channels and refuses a build number at or below one already published. It rechecks current release state immediately before publication, including stable version/source ordering and the selected nightly's tag, manifest, and complete uploaded asset set. If an old run finishes after a newer release, start a fresh run. Use **Publish inspected release draft** for a draft retained for testing; GitHub's manual **Publish release** button does not run these checks.

Build ordering and Android signer checks use the paginated release listing.
New releases include a hidden `cinlum-history-v1` comment in the attested notes.
It supplies the public metadata needed to reconstruct the manifest from the
listed packages. The checks accept that reconstruction only when its byte count
and SHA-256 match the uploaded manifest. Keep the comment intact.

Older releases and incomplete listings require verified manifest downloads.
Each invocation allows up to 64 uncached manifest downloads across history,
signer and source checks combined. If the limit is reached, publication stops
for review of the unindexed history. Exact nightly promotion still verifies
the uploaded manifest and checksum files directly.

## Nightly releases

The workflow must first be merged into main. Scheduled checks run at minutes 17 and 47 each hour and request every release platform. A scheduled nightly publishes only when the current main commit has not already shipped in an all-platform nightly and at least six hours have elapsed since the latest nightly publication of any scope. A macOS-only manual nightly therefore does not prevent a later full nightly at the same commit once the interval has passed. The first nightly can publish without a previous one. Scheduled runs recheck both conditions under the publication lock and skip tagging when another publication has fulfilled the schedule. Failed checks stop publication.

To pause automatic nightlies, set the Actions repository variable **PAUSE_NIGHTLY** to **true** under **Settings → Secrets and variables → Actions → Variables**. Removing it or setting it to false resumes the schedule. Manual nightlies bypass the pause, interval and unchanged-source checks.

Before enabling scheduled publication, configure the Actions secret `NIGHTLY_VARIABLES_READ_TOKEN` with [read access to repository variables](https://docs.github.com/en/rest/actions/variables#list-repository-variables) for this repository only. The [built-in workflow token permissions](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#defining-access-for-the-github_token-scopes) omit Variables. Scheduled candidates check this access before the platform builds and again during publication. A missing reader, an unreadable or incomplete response, or an invalid pause value stops publication.

When main advances during a build or stable targets an older nightly, GitHub can deny tag creation with HTTP 403 if workflow files have changed. For these releases, configure a separate fine-grained Actions secret `RELEASE_TAG_TOKEN` restricted to this repository with **Contents** and **Workflows** read/write. Only the tag creation request uses it. Without it, tag creation uses the built-in workflow token. A denial stops the run before drafting and never retargets the release to newer code.

Under the publication lock, the scheduled job checks the hold before creating a tag and again after upload. If the second check sees a hold, the release stays in draft. Otherwise the job rereads the draft, clears cached tag resolutions, and checks that the current tag still resolves to the verified commit. It reads **PAUSE_NIGHTLY** one last time, then sends the publication PATCH only if that read reports no hold. This catches a hold set during draft or tag verification if the final response includes it.

These requests are separate. A tag move or draft edit during the final hold request can go undetected. A hold set while that request is in flight can also arrive too late if GitHub already read the variable. Avoid edits to the draft or tag during publication. To stop outstanding scheduled runs, cancel them as well as setting the hold. Neither action can reliably interrupt a PATCH already in flight or retract a public release.

To start one manually:

1. Open **Actions → Release → Run workflow**.
2. Select branch **main** and channel **nightly**.
3. Leave **nightly_tag** and **nightly_manifest_sha256** empty.
4. Check only the operating systems you want: **macos** (Apple silicon), **windows** (x64), **linux** (x64 and ARM64), and/or **android** (signed APK). All four are checked by default. At least one must remain selected.
5. Leave **Publish** off to inspect a draft, or enable it to publish after the selected checks succeed.

For a **macOS-only nightly**, leave **macos** checked and uncheck **windows**, **linux**, and **android**. The resulting downloads include the Apple silicon PKG installer, plus the required source and integrity files.

Desktop installers and the source archive build alongside platform checks from the same frozen commit. A failed gate can leave workflow artifacts for inspection. Android signing and publication still require the gate to pass.

A partial nightly runs only the selected OS-specific CI and packaging jobs, plus shared source, version, dependency and security checks. macOS/Linux playback jobs run only for the corresponding selected OS. The Apple mobile simulator/device checks run with the full selection only; iOS, iPadOS and tvOS are source-build targets, not downloadable release options. The matching complete source archive, manifest, checksums and attestations are always included. Release notes and the signed manifest explicitly record which platforms were built.

Scheduled nightlies publish automatically with all platforms. Manual dispatch defaults to nightly, all platforms selected and Publish off.

## Promote a tested nightly to stable

Stable selection checks the desktop build script at the nightly’s exact source commit, even for a partial nightly that omitted macOS. Both the default deployment target and the app’s `LSMinimumSystemVersion` must be 15.0. If either still specifies macOS 14, preparation stops before building. Publish and test a newer nightly, then select that tag and digest. The `highest` shortcut stops on an incompatible selection without falling back. This check applies to new builds only. Already inspected drafts retain their original inventory.

1. Download and test a **published** nightly. Verify the packages against its checksums and retain the SHA-256 of the exact `release-manifest.json` you tested. Run `shasum -a 256 release-manifest.json` to print the digest. Check its source commit, selected platform builds, and relevant platform limitations.
2. Open **Actions → Release → Run workflow**, using branch **main**.
3. Choose channel **stable**.
4. Enter the exact **nightly_tag** you tested, for example **v1.0.0-nightly.20261212.101**, and its 64 lowercase hex digits in **nightly_manifest_sha256**. A missing or mismatched digest stops selection. To select the highest-version published nightly independently of prior testing, explicitly enter `highest` and leave the digest blank. Preparation resolves that choice once and pins the exact tag, commit and asset identities. Check the selected tag before approving publication.
5. Leave **Publish** off for a draft, or enable it to publish after the full release gate succeeds.

The preparation job's **Release selection** summary and **candidate-metadata** artifact show the chosen nightly, source commit, version, platform scope, and previous release. Promotion requires a published nightly from main history with a matching manifest and the exact declared asset set (selected OS packages plus source, manifest, checksums and any declared full notes file). Published macOS manifests predating `macos_architectures` still require both the Intel and Apple silicon archives for verification. New macOS builds record `["arm64"]`. Selection and scheduled coverage checks verify the manifest and SHA256SUMS bytes against GitHub’s digests. The checksum list must match the manifest digest and every declared package and full notes digest, with exactly one entry per file. The stable stamp and signed manifest retain the nightly release ID and each uploaded file’s ID, size and digest in `source_nightly_identity`. Publication and inspected-draft finalization reject replaced assets, including a replaced manifest or checksum file. A stable draft missing this identity requires a fresh build. Draft, missing, incomplete, divergent, or already superseded stable candidates fail before packaging. The workflow never silently substitutes current main for the tested snapshot.

Stable always runs the full CI gate and rebuilds all four desktop packages, the signed Android APK and the source archive from the same application source, regardless of the OS checkboxes or the selected nightly's scope. A partial published nightly can be promoted, but the omitted platforms must pass the full stable gate; the release notes record the tested nightly's narrower scope. Stable uses stable version/build metadata and a new Android upgrade code. It is not a relabeling of nightly binary files. The reviewed release tooling comes from the dispatch commit on main, which can be newer than the application commit; both identities are recorded in the manifest.

Equivalent commands:

~~~bash
gh workflow run release.yml --repo Dwayne1337/cinlum --ref main -f channel=nightly -F publish=false
# macOS-only nightly draft:
gh workflow run release.yml --repo Dwayne1337/cinlum --ref main -f channel=nightly -F macos=true -F windows=false -F linux=false -F android=false -F publish=false
# Android-only nightly draft:
gh workflow run release.yml --repo Dwayne1337/cinlum --ref main -f channel=nightly -F macos=false -F windows=false -F linux=false -F android=true -F publish=false
TESTED_MANIFEST_SHA256=$(shasum -a 256 release-manifest.json | cut -d " " -f 1)
gh workflow run release.yml --repo Dwayne1337/cinlum --ref main -f channel=stable -f nightly_tag=v1.0.0-nightly.20261212.101 -f nightly_manifest_sha256="$TESTED_MANIFEST_SHA256" -F publish=false
~~~

Change publish to true only when you intend the workflow to make the completed release public. Dispatching from a branch other than main is rejected, and an existing release tag is never overwritten.

## Publish a tested existing draft

The inspected manifest determines which Mac archives must be present. Legacy macOS drafts without `macos_architectures` require both ARM64 and Intel. Drafts declaring `["arm64"]` require only ARM64 and reject extra Intel files. Both formats undergo the same checksum, attestation and publication-order checks.

If you roll back packaging changes, retain the dual-format readers in release selection, history reconstruction and draft finalization. Restoring an older runner matrix cannot change existing manifests. Before resuming releases, run the release tests against both formats. Never edit a tested manifest or remove an archive to fit a different matrix.

Stable notes use the previous stable tag and the exact commit it resolved to at selection. The manifest records both in `previous_tag` and `previous_commit`. The workflow checks the commit around note generation and rechecks the baseline before publication. If the tag moves to another commit, a newer baseline appears, or the draft names a baseline without recording its commit, prepare a fresh draft and review its updated notes.

When a release was created with **Publish** off, keep that exact draft for testing. Download its packages, matching source, `release-manifest.json`, and `SHA256SUMS`; verify the checksums and attestations, inspect the release notes, and test every selected platform. The attested manifest binds the exact UTF-8 Markdown body in `release_notes_sha256`. Edits to the notes, including line endings, prevent publication. Rebuild drafts created before this field was added. Record the SHA-256 of the manifest you inspected:

~~~bash
# macOS; on Linux, use sha256sum release-manifest.json
shasum -a 256 release-manifest.json
~~~

1. Open **Actions → Publish inspected release draft → Run workflow** and select **main**.
2. Enter the exact draft **tag**, whether nightly or stable.
3. Paste the 64-character lowercase **manifest_sha256** from the manifest you tested.
4. Run the workflow to verify and publish those existing assets.

~~~bash
gh workflow run finalize-release.yml --repo Dwayne1337/cinlum --ref main \
  -f tag=v1.0.0-nightly.20261212.101 \
  -f manifest_sha256=PASTE_THE_64_CHARACTER_HASH_YOU_VERIFIED
~~~

This workflow downloads existing assets by their GitHub IDs. It verifies the complete selected asset set, file sizes, GitHub asset digests, every package checksum, the inspected manifest digest, and both signed attestation predicates for every file. The attestations must come from Cinlum's original `release.yml` at the recorded main workflow revision; the custom predicate must equal the inspected manifest, including its application commit and Android signer when present. The original source and workflow revisions must remain in the dispatch commit's reviewed main history. Missing hashes or attestations fail verification; an older incompatible draft needs a fresh release run.

Under the same publication lock as new releases, it then rechecks the exact draft, tag, notes and asset identities, current build/version/source ordering, the selected nightly for stable promotion, and the retained Android update identity. It makes the existing draft public without rebuilding, replacing assets, regenerating notes, moving its tag, or changing the tested platform selection. Nightlies remain prereleases and never become Latest; stable becomes Latest.

An incomplete, changed, or superseded draft is refused. Inspect a changed draft again, or create a fresh release if its identity or ordering is no longer valid. Do not edit the draft during finalization. Repository administrators can still edit or publish through GitHub outside the workflow lock; use this workflow as the supported publication path and retain repository access controls.

## Changes and contributors

Release notes lead with changes and contributor credits. PR titles and labels populate Features, Fixes, Performance, Accessibility and interface, Documentation, Dependencies, and Other changes using .github/release.yml. Each entry links the PR and credits its author. New contributors and a contributor thank-you section are included; longer lists have a short highlights section and retain the complete list. Dependabot updates and PRs labeled `skip-changelog` are excluded from the notes, highlights, counts, and contributor credits. Dependency changes by other authors remain eligible.

Before creating a tag, the workflow measures the final Markdown including the hidden history index. Notes of up to 125,000 characters stay inline. For longer notes, the release body keeps the summary, contributor credits, full changelog or source history link, build details and a link to `release-notes-full.md`. This extra asset contains the complete original Markdown. The signed manifest records its filename, byte count and SHA-256 under `full_release_notes`. Verify it alongside the other downloads using `SHA256SUMS` and both attestations. If even the summary and index exceed the limit, the workflow stops before creating a tag.

Stable notes compare against the **previous stable**, so they include all changes since the last stable even when those changes appeared in several nightlies. Nightly notes use the newest earlier nightly in the selected source's ancestry that covers every selected platform, falling back to a covering stable. For example, an all-platform nightly skips a more recent macOS-only baseline so its notes still include changes Windows, Linux, and Android users have not received. If no covering baseline exists, the notes list merged PRs in the exact source history. Full changelog/source-history links are retained.

Stable notes link the tested nightly and disclose its original platform scope when it was partial. Partial nightly notes identify their available downloads near the top. Download requirements for the included platforms, application and workflow commits, signing limitations, and attribution links appear in a collapsible build-details section. No external writing service or additional API key is required.

## What must pass

The release workflow calls the same reusable CI workflow as a pull request. Ordinary PR/push CI, scheduled nightlies and stable releases retain the complete gate, including all desktop platforms, native Apple simulator tests, unsigned Apple device builds, Android unit/lint/emulator tests, dependency review where applicable, and Rust vulnerability checks. Partial manual nightlies require every selected platform job and all shared checks to succeed, and require unselected jobs to be skipped.

Only after the gate succeeds does it build release artifacts from the frozen source. A full release requires all supported platforms; a partial nightly requires exactly the selected OS packages and the source archive:

- macOS Apple silicon PKG installer.
- Windows x64 EXE installer.
- Linux x64 and ARM64 AppImages.
- Signed Android APK containing both supported ABIs.
- Matching source archive with exact vendored Rust dependencies, Android runtime source archives and native build provenance, license notices, and rebuild instructions.

Missing selected artifacts and extra unselected artifacts both fail publication. `release-manifest.json` records the release's `platforms` list; a stable promotion also records the original `source_nightly_platforms`. Older manifests without a platform field retain the original all-platform requirement. Explicit empty or invalid selections are rejected.

| Selection | Binary artifacts | Required source and integrity files | Total uploaded files |
| --- | --- | --- | --- |
| Full nightly or stable | Four desktop installers, four feeds, four update packages and one Android APK | Source archive, release manifest, SHA256SUMS | 16 |
| macOS-only nightly | Apple silicon PKG installer, feed and update package | Source archive, release manifest, SHA256SUMS | 6 |
| Android-only nightly | One signed APK | Source archive, release manifest, SHA256SUMS | 4 |

Add one file to the totals above when the manifest includes `full_release_notes`.

The source archive starts from Git-tracked files at the frozen commit. It never packages a developer's working folder, private Git history, local signing directory, database, or build cache. Its deliberate version-stamp changes match those used to build the binaries.

Source packaging validates the copied Rust dependency notices with an empty Cargo cache in offline mode. It also collects the Android runtime sources described by licenses/android-source.json, verifies their exact hashes and sizes, and fails if a required source is missing or changed. The android-source/ directory contains Java/Kotlin source archives plus native source and build provenance for the libraries present in the APK.

The publication job creates release-manifest.json and SHA256SUMS, verifies them, creates attestations, creates a version tag without overwriting an existing tag, and uploads a draft. The standard GitHub build attestation identifies the workflow revision. An additional signed predicate of type https://cinlum.com/attestations/release/v1 covers the same assets and records the application's selected commit, source nightly and its scope, workflow commit, release platforms, and artifact digests through the release manifest. The job verifies the exact file names, completed upload states, sizes and SHA-256 digests of all files, including the manifest and SHA256SUMS, before making the release public when requested. Nightlies are always prereleases and never change Latest.

## Signing and distribution scope

Before running an Android release, create the **android-release** environment
under **Settings → Environments**. Under **Deployment branches and tags**,
choose **Selected branches and tags** and allow only the branch `main`.
Leave tags disallowed. Require reviewed pull requests on `main`, including
changes to release workflows. The Android job runs after candidate selection
and CI, which check the selected source against reviewed main history.

Configure these four **environment secrets** in **android-release**. Remove
any same-named repository secrets and exclude this repository from any
organization-wide grants for those keys so other jobs cannot inherit them.
If you require environment approval, scheduled Android builds also wait for it.

| Secret | Purpose |
| --- | --- |
| ANDROID_KEYSTORE_BASE64 | Base64-encoded release keystore |
| ANDROID_KEYSTORE_PASSWORD | Keystore password |
| ANDROID_KEY_ALIAS | Signing-key alias |
| ANDROID_KEY_PASSWORD | Signing-key password |

The unsigned Android build runs alongside platform checks without access to the release environment. The signing job requires both the build and the complete selected gate. It retrieves the artifact by ID, checks its digest and alignment, then signs with Build Tools 36.0.0. The unsigned workflow artifact expires after seven days and is excluded from publication. Rerun the whole workflow if the artifact has expired.

Use one persistent release key for both channels. Losing it prevents ordinary upgrades to previously installed APKs. Keep its recovery copy outside Git in a secure place. When Android is selected, the workflow decodes the key only into the runner's temporary directory, never prints it, and deletes that temporary file even when the build fails. A missing key or an unsigned APK fails a release that includes Android. Nightlies without Android skip the signing job and do not require these secrets; every stable release requires them.

Pull-request CI has no signing credentials and can build an unsigned Android release for compilation checks. Android signatures are verified before release packaging. The build records the single signer's public SHA-256 certificate fingerprint, bound to the exact APK digest; publication verifies that binding and includes the fingerprint in the attested release manifest. The first published Android release establishes this update identity. Every later Android build and final publication must match all retained published Android manifests, including when the latest release is for another OS. Missing historical identity or a different key fails closed. Retain the published Android manifests: repository administrators can delete or change release history, so this check does not replace secure key recovery or repository access control. Key rotation or multiple APK signers require a separately reviewed Android upgrade strategy; replacing signing secrets is not an update migration.

macOS apps currently use an ad-hoc signature, without Developer ID notarization. Windows builds currently have no Authenticode certificate. The release notes and installation guide state this explicitly. Do not describe those builds as notarized or store-signed.

Each desktop build bundles playback libraries and emits a Velopack feed and full update package alongside the installer. Preserve the feed and package filenames. The updater verifies package hashes against the feed obtained over GitHub HTTPS. The feed has no independent signing key. Manifests with `desktop_format: velopack` require these files. Older manifests retain their original archive checks.

**iOS/iPadOS/tvOS are source-build platforms in this release system.** CI compiles and tests them. Public Apple mobile binaries are deliberately excluded until all MPVKit static-framework source and relink inputs have been verified and packaged, and an intended distribution signing route has been configured.

## Failed and interrupted runs

A failure before publication creates no public release. A failure during upload leaves a draft for inspection. Tags and assets are never force-updated or overwritten automatically.

If a draft exists, inspect its exact commit and assets before deciding how to recover. A complete, still-current draft can be published through **Publish inspected release draft** after testing; a partial upload or failed attestation must be replaced by a fresh release run. Do not rerun with a moved tag. A published stable tag must never be reused; fix the issue in a new patch version. A fresh nightly run creates a new unique prerelease.

Delete an abandoned draft/tag only as a deliberate maintainer decision after verifying that it was never published or used; the workflow will not do this for you.

## Repository configuration

Use main as the default and development branch. Protect it from force pushes and deletion, require pull requests and the **All supported platforms passed** check, and restrict release workflow modification to reviewed changes. Nightly and stable identify release channels and immutable tags, not separate long-lived branches. Enable private vulnerability reporting and secret scanning/push protection where available.

GitHub Actions needs permission to create releases only in the final publication job; workflow defaults remain read-only. Actions are pinned to immutable commits and updated through Dependabot.

Standard GitHub-hosted compute is free for public repositories. Larger runners, concurrency, storage, and job-duration limits still apply. CI uses standard runners, cancellation of superseded PR runs, and seven-day diagnostic/artifact retention. Release assets provide the durable downloads.

## Maintainer verification

For a first release or a workflow change, pause scheduled nightlies and start with a manual nightly draft. Download its artifacts, verify SHA256SUMS and attestations, test every selected platform build, and inspect the source archive's rebuild instructions. Check the manifest's platform list and release notes against the actual downloads. Use **Publish inspected release draft** with that manifest's digest to publish the tested nightly, then promote that published nightly to a stable draft and test its full set of packages before finalizing it through the same workflow. Resume scheduled nightlies when ready. Stable publication remains an explicit maintainer decision even while new nightly builds continue.
