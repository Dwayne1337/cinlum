# License inventory maintenance

This directory preserves third-party license/copyright notices and records where
they came from. It does not relicense dependencies under Cinlum's GPL license.

## Refreshing a dependency change

1. Update the dependency and its lockfile deliberately.
2. Run `python3 scripts/android-credits.py --write --write-locks` when Android
   dependencies change. This resolves release, unit-test, and instrumented-test
   classpaths and copies their embedded notices and POM attribution metadata.
3. Run `python3 scripts/credits.py --write` to update the Rust inventory and the
   combined credits document. Missing root license files must be recovered from
   the package's immutable upstream source and recorded in `upstream-sources.json`.
4. Run both commands with `--check`. CI performs these checks independently.

An Android runtime change also requires reviewing `android-source.json`: keep
the exact Maven source JAR hashes and any native source/build revisions current.
Run `python3 scripts/android-source.py --check` for coverage. Release source
packaging calls `--bundle DESTINATION` to fetch and verify the actual sources;
APK packaging calls `--verify-apk FILE` to reject unaccounted native libraries.
The source bundle and rebuild process are described in `android-source-README.md`.

`rust/` and `android/` are generated from the exact resolved package archives.
Rust archive checksums come from `Cargo.lock`, so a registry-cache checkout and
the corresponding vendored source archive produce the same inventory. Android
embedded notices and archived POMs retain their original bytes in short,
SHA-256-named `.txt` files under `android/notices/` and `android/poms/`. The
inventory maps every notice to its package, artifact filename, and original
archive entry, including nested JAR paths. It also retains each POM's original
filename and primary/parent order. Identical bytes share a file without dropping
any attribution. These POMs document upstream attribution and are not independently
buildable Maven projects. The actual resolved Android dependency graph remains
locked in Gradle and reviewed by CI, including dependency-security checks.
Do not edit copied license texts. `upstream/` and `android-upstream/` preserve
omitted upstream material with source URLs and SHA-256 hashes. A standard license
reference is explicitly marked as such when an older upstream distribution has
only a manifest license declaration; it is not presented as an upstream-authored
copyright notice.

`assets/` contains the original bundled font and shader notices; their source
hashes are recorded in `asset-sources.json`. Cinlum splits Anime4K highlight
statistics and clamping around the CNN passes and keeps alpha independent of
the RGB corrections. The two stages share the original Anime4K Clamp Highlights
notice. The selected ArtCNN C4F16 shader uses fragment passes for OpenGL,
preserving the upstream convolution weights and channel order.
`rust-std/` contains the attribution
inventory shipped by the pinned Rust toolchain, independently of Cargo crates.

`apple/dependencies.json` records MPVKit's selected iOS framework archives,
checksums, and immutable build repositories. Updating MPVKit or FFmpeg requires
refreshing that provenance and reviewing the actual source inputs. Public Apple
binary releases remain disabled until all corresponding-source/relink inputs
have been verified; desktop and Android release packaging is separate.

To assemble a distribution's notice directory, run:

```bash
python3 scripts/credits.py --bundle /path/to/staging/licenses
```

Keep the resulting nested directory structure intact. Root `CREDITS.md` is
generated from `credits-header.md` and the locked inventories; edit the header,
then regenerate, instead of changing the generated table by hand.
