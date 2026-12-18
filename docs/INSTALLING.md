# Installing Cinlum

Use [GitHub Releases](https://github.com/Dwayne1337/cinlum/releases) for stable downloads and prereleases. The project website is [cinlum.com](https://cinlum.com).

## Choose a channel

Stable versions use names such as 1.0.0. Nightlies use names such as 1.0.0-nightly.20261212.101. Each nightly is a separate immutable prerelease tied to one commit. A nightly can have regressions and is never marked as the latest stable release.

The release manifest lists the version, commit, file sizes, and SHA-256 hashes. Download SHA256SUMS alongside your download. On macOS use shasum -a 256; on Linux use sha256sum; on Windows use Get-FileHash -Algorithm SHA256. Compare the output with the matching filename before opening a download. GitHub build attestations additionally identify the workflow that produced the assets.

## Switching desktop versions after a Plex match change

After using **Fix Match** or **Unmatch**, stay on a version that checks pending Plex matches. Older versions can open the same database but ignore these checks. A Watchlist edit from Library details in an older version can add or remove the previous title.

Cinlum instances sharing a data directory prevent **Fix Match** and **Unmatch** from overlapping a Library Watchlist edit for the same title. Plex accepts the Watchlist request by Discover ID without checking the Library match. Another device or a delayed change on Plex can still change the match after Cinlum checks it.

If Plex did not confirm a change, check the movie or series in Plex Web. A delayed request can still take effect after a retry. While the result is uncertain, use Plex Web to edit your Watchlist directly from the intended title. Avoid running older desktop versions against the same data directory.

Restoring local data cannot cancel a request Plex received. If you already switched versions, review the affected titles in your Plex Watchlist and correct any unintended edits there. Reinstalling a newer Cinlum version cannot reverse those edits.

## Plex history and older builds

Quit other instances using the same data directory before upgrading. Before the first upgrade, reconnect your original Plex account and let pending watched edits and playback positions sync. If the account was disconnected during that upgrade, Cinlum keeps those older records but cannot tell whether they came from a linked or manual connection. Signing in again will not send them. Check the original account on Plex, reapply missing watched choices and resume playback at the desired position.

After upgrading to a build that separates linked and manual Plex history, keep using a compatible build with that data directory. An older build can open the database but cannot see migrated history. It may report a storage error for a title with pending changes. Other edits made by the older build can remain unavailable after upgrading again.

Before downgrading or changing how you connect to Plex, stop playback and let both watched edits and playback positions sync. Verify the watched status and resume position on Plex before using a separate data directory. If either is still pending, avoid playing or editing that title in another build or directory. Separate directories cannot order their updates, so an older position can reach Plex after newer playback. If you already used both directories, let the original queue finish syncing, then restore the desired watched status and resume position.

For a desktop downgrade, quit Cinlum and launch the older executable with `CINLUM_DATA_DIR` set to a separate, empty private directory. Use the original directory again only with a compatible build. There is no automatic merge between directories. If you already opened the original directory with an older build, quit it, reopen with a compatible build and check your watched choices against Plex before making further changes.

## macOS

Open the Apple silicon `.pkg` on macOS 15 or later. Follow the installer prompts, then launch Cinlum from Applications.

The app is ad-hoc signed and lacks Apple notarization. If macOS blocks the installer, verify the release first, then use **System Settings → Privacy & Security → Open Anyway** if available.

## Windows

Run the x64 `.exe` installer. It installs Cinlum for your Windows account. Windows may show a SmartScreen warning because the installer lacks an Authenticode certificate. Verify the download before proceeding.

New installers use `%LOCALAPPDATA%\Cinlum.Desktop`. If an older installer reports “Failed to remove existing application directory”, close Cinlum and run the updated installer. Keep `%LOCALAPPDATA%\cinlum` intact. It can contain your profiles and library database.

If Cinlum 1.0.0 is already installed and working, use **Check for updates**. In-app updates keep the existing install location. Running a second installer can leave two copies. The old uninstaller can remove the profile directory, so avoid using it to switch locations.

For installations under `%LOCALAPPDATA%\Cinlum.Desktop`, open **Settings → Apps → Installed apps**, find **Cinlum**, and choose **Uninstall** to remove the app.

## Linux

Save the x64 or ARM64 `.AppImage` in a folder you can write to so Cinlum can replace it during updates. Enable execution in the file properties or run `chmod +x` followed by the filename. Open the AppImage to launch Cinlum. Builds target Ubuntu 24.04 or compatible systems with AppImage support.

## Desktop updates

In **Settings → General → Update channel**, choose **Stable** for stable releases only or **Nightly** to include early builds. The choice applies to all profiles on this desktop and persists across restarts. Switching channels keeps your installed version until a newer release is available.

Cinlum checks for updates when you open the desktop app. You can also choose **Settings → General → Check for updates**. When an update is available, choose **Update and restart** above your profile in the sidebar or in Settings. Cinlum downloads the full update for your platform and restarts. Playback libraries are included. The JSON feeds and `.nupkg` files on GitHub are for the updater.

If you used the experimental installer, quit that copy and install the official release once. The experimental builds use a separate update feed.

## Android

Download the signed APK and allow installation from the application you used to download it. The same release signing key is used for stable and nightly builds, so upgrades retain the same application identity. Android allows only one version of the com.cinlum.android app at a time.

Android may refuse switching to an older build, including an older stable build after a newer nightly. Choose a newer build from the desired channel; uninstalling to force a downgrade removes local app data. The automated publication gate rejects a build number lower than an already published release.

The application supports ARM64 and x86_64 phones/tablets from Android 8 onward. Keep the APK's bundled license assets with any redistributed package. The release workflow refuses to publish an unsigned Android APK.

## iPhone, iPad, and Apple TV

These platforms are currently supported as source builds, with simulator tests and unsigned device compilation in CI. There are no App Store/TestFlight download links in this repository.

Follow [BUILDING.md](BUILDING.md), then choose your own Apple signing team in Xcode. Simulator tests do not require a paid developer account. Physical-device installation requires a usable signing identity and provisioning. Apple media libraries carry their own LGPL/source-relink requirements; see [the notices](../THIRD_PARTY_NOTICES.md). The public release workflow deliberately does not distribute Apple mobile binaries until their complete codec source provenance is covered by the release package.

## First run

Create a local profile, connect a server, and select the libraries you want to browse.
Cinlum stores profiles and settings in its own `cinlum.sqlite3` database.
The macOS app bundle and the iPhone, iPad and Apple TV source builds register
`cinlum://` links. On Windows and Linux, pass the link as a command-line
argument to the desktop executable. Android does not register this scheme.
