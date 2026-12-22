<div align="center">
  <img src="assets/cinlum.png" alt="Cinlum" width="112" height="112">
  <h1>Cinlum</h1>
  <p><strong>Your media servers. One native player.</strong></p>
  <p>
    <a href="https://cinlum.com">Website</a> ·
    <a href="https://github.com/Dwayne1337/cinlum/releases/latest">Download</a> ·
    <a href="https://github.com/Dwayne1337/cinlum/releases">All releases</a> ·
    <a href="docs/BUILDING.md">Build from source</a> ·
    <a href="CONTRIBUTING.md">Contribute</a>
  </p>
  <p>
    <a href="https://github.com/Dwayne1337/cinlum/actions/workflows/ci.yml"><img src="https://github.com/Dwayne1337/cinlum/actions/workflows/ci.yml/badge.svg?event=pull_request" alt="Pull request CI status"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-63e5e8" alt="GPL-3.0-only"></a>
    <a href="https://github.com/Dwayne1337/cinlum/releases/latest"><img src="https://img.shields.io/badge/download-stable%20or%20nightly-63e5e8" alt="Download the latest stable release or browse nightly builds"></a>
  </p>
</div>

Cinlum brings **Plex, Jellyfin, and Emby** together in a fast, native app. Connect your servers, browse your libraries, and play your movies, shows, and music from one place.

The desktop app is built in Rust with GPUI. iPhone, iPad, and Apple TV use SwiftUI. Android uses Kotlin and Jetpack Compose. A shared Rust core keeps profiles, server connections, and library behavior together across the apps.

## What you get

- **Your servers, together.** Connect Plex, Jellyfin, and Emby, with profiles and a combined library experience.
- **Native on every screen.** A desktop interface, a touch interface, and an Apple TV interface built for their platforms.
- **Playback with control.** Supported playback settings update as you change them. Desktop can reopen eligible videos at the current position when quality changes. On mobile and Apple TV, server quality changes apply to the next stream. Desktop playback uses mpv, with audio tracks and subtitles. macOS adds its native rendering path and optional shader processing; Windows and Linux currently use software rendering. iPhone and iPad use MPVKit for original media and AVFoundation for compatibility streams.
- **More than a play button.** Desktop includes downloads, Watch Together, and library administration where your server permissions allow them.
- **An app that fits your setup.** System, light, dark, and OLED appearances, with preferences remembered per profile.
- **Open source.** The app is GPL-3.0-only. The source, build scripts, dependency credits, and release process live here.

Features vary by platform. On Android, open **Library** and scroll to **Media & Social** for downloads, playlists, live TV, discovery and Watch Together. Downloads support offline playback and watch history sync. Saved rules do not yet schedule downloads. DVR listings are read-only.

### Finding shows and using the player

- On iPhone, iPad and Android, swipe through up to five picks on **Home**. Play one directly or open **Details**. The picks follow your visible shelves. Turn off **Featured Banner** in the Home layout settings to start with your shelves instead.
- Open **Search** with the field empty to browse recommendations from your servers and connected catalogs. Select a person to see their movies and shows, or a catalog title to look for copies in your libraries.
- Find **Watchlist** in the tab bar on iPhone and Android phones, the sidebar on iPad and wide Android screens, or the Apple TV tabs. Sign in to Plex to see saved titles. The **Movies** and **Shows** filters apply to this list.
- Open **Library** on iPhone and Android, **Libraries** on Apple TV or the iPad sidebar for **Playlists**. In a library, apply **Unwatched** and scroll to load further pages automatically.
- On an episode page, select the series name to browse all seasons or the season and episode label to open that season. On iPhone, iPad and Android, choose a season under **Episodes** to switch the list in place. Use **Read more** to expand a long synopsis.
- On iPhone, iPad and Android, tap the video to show the controls. The down arrow keeps it playing while you browse. Use **Next episode** when another episode is available, even with autoplay off. Playback controls in a Watch Together room depend on your role.
- Use **Picture in Picture** to watch outside the app on supported devices. Some Plex files require server conversion for system PiP. For original audio and subtitle choices while browsing, use the in-app mini player.

### Buffer Ahead and Buffer Behind

Choose Automatic or a target from 30 seconds to 5 minutes in Settings → Playback or in the player (Version & quality on desktop). The target updates during playback. A paused player may wait until you resume to read more.

On desktop, **Buffer Behind** sets a separate RAM limit for quick rewinds. Choose Off, 25 MiB, 50 MiB (default), 128 MiB, 256 MiB, or 512 MiB. Played media cannot use spare forward buffer space. Lowering the limit takes effect as the player reads new packets. The amount of time you can rewind depends on the bitrate.

Desktop read-ahead uses RAM only. High-bitrate video may reach the memory limit before the selected duration.

| Target | Maximum forward buffer |
| --- | ---: |
| Automatic or 30 seconds | 512 MiB |
| 1 minute | 1 GiB |
| 2 minutes | 2 GiB |
| 5 minutes | 4 GiB |

When a stream opens or the target changes, Cinlum limits the budget to the smaller of one eighth of installed RAM and one quarter of available RAM, with a 150 MiB minimum. The buffer grows as data arrives.

### Companion Remote

On Android, desktop, iPhone, iPad and Apple TV, turn on **Companion Remote** in Settings to control the current video or music player. On Android the listener stops when the app moves to the background. Use it only on a trusted network. The listener accepts unencrypted WebSocket connections on all IPv4 interfaces. Keep the port private and share the pairing code only with your controller.

A compatible controller connects to `ws://<player-address>:<port>` using the port shown in Settings (default `48632`). After the player sends its welcome message, send `{"pair":"<code>"}` as a text message within 30 seconds. Keep any leading zeros. Send one command per message, for example `{"command":"pause"}`. The available commands are `play`, `pause`, `toggle`, `seek_forward` and `seek_backward`. Each seek moves ten seconds.

Once pairing starts, new connections cannot take your place, even if they share your IP address. If the player is busy, you may need to wait for the welcome message or reconnect.

Turning the remote off or switching profiles ends the session. Apple apps also end the session when they leave the foreground. Reconnect with the new code when the listener restarts.

## Install

[Download Cinlum](https://github.com/Dwayne1337/cinlum/releases/latest) opens the latest **stable** release. Until the first stable release, GitHub opens the releases list, where you can choose the newest published **nightly**.

Nightly builds preview changes on main. A manual nightly can target selected platforms such as macOS only; each release lists its available downloads. After testing a nightly, a maintainer promotes that exact source commit to **stable**, with a fresh full-platform build and test gate; newer changes stay in nightly until they are ready.

| Platform | Download |
| --- | --- |
| macOS 15+ | Apple silicon PKG installer |
| Windows | x64 EXE installer |
| Linux | x64 and ARM64 AppImages |
| Android 13+ | Signed APK for ARM64 and x86_64 |
| iPhone / iPad | Build from source with Xcode for iOS / iPadOS 17+ |
| Apple TV | Build from source with Xcode for tvOS 17+ |

Desktop downloads include playback libraries. Cinlum checks for updates at launch. When a new version is available, choose **Update and restart** above your profile in the sidebar. Current macOS downloads are ad-hoc signed and lack notarization.

[Installation and first run](docs/INSTALLING.md) covers installation, signatures, checksums, and initial setup.

## Connect your library

1. Open Cinlum and create a local profile.
2. Add a Plex account or enter your Jellyfin or Emby server address.
3. Choose your server and libraries, then start watching.

Cinlum is a client for media you can access on your servers. It does not host a streaming catalog or include movies or TV subscriptions. Server availability, permissions, and transcoding support affect playback. Prefer HTTPS when connecting over an untrusted network.

## Built in the open

Every pull request runs a cross-platform pipeline: Rust tests and linting, Linux/macOS/Windows release builds, native iPhone/iPad/Apple TV simulator tests, Apple device compilation, Android JVM tests and lint, and installed-app tests on Android emulators.

Automatic nightlies cover all release platforms, with at least six hours between nightly publications. Manual nightlies can select macOS, Windows, Linux, and Android individually and run their platform checks plus shared checks. Stable promotion is always manual and rebuilds every release platform from the tested source. Release notes list changes, contributors, and available downloads; every release includes matching source, dependency notices, checksums, and a release manifest. [VERSION](VERSION) sets the development base; release tags identify the exact tested snapshot. Nightlies never replace the stable download.

- [Build and development guide](docs/BUILDING.md)
- [Release process and versioning](docs/RELEASING.md)
- [CI coverage](docs/CI.md)
- [Credits and dependencies](CREDITS.md)
- [Third-party notices](THIRD_PARTY_NOTICES.md)
- [Security policy](SECURITY.md)

## Contributing

Bug reports, platform fixes, accessibility improvements, and tests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request. Include your platform, app version, and steps to reproduce when reporting a problem; remove server tokens and private media information from logs.

Keep changes focused. Discuss substantial features in an issue before starting work so the implementation and platform scope are clear.

## License and acknowledgments

Cinlum is an independent project. Plex, Jellyfin, and Emby do not sponsor or endorse it.

The application source is licensed under **[GNU GPL version 3 only](LICENSE)**. Third-party components retain their own licenses and copyright notices. [CREDITS.md](CREDITS.md), [COPYRIGHT](COPYRIGHT), and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) record those attributions. [TRADEMARKS.md](TRADEMARKS.md) explains project identity and third-party names.
