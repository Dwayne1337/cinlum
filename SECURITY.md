# Security policy

## Reporting a vulnerability

Use [GitHub private vulnerability reporting](https://github.com/Dwayne1337/cinlum/security/advisories/new) when it is available. If that entry point is not enabled, open an issue asking for a private reporting channel without including exploit details, credentials, personal server URLs, or user data.

Include the affected Cinlum version, platform, impact, and the minimum information needed to understand the issue. Do not test against another person's server or account.

## Supported versions

Security fixes target the latest stable version on main. Nightly builds are development snapshots and can contain regressions. Use the latest stable release for ordinary use.

## Trust boundaries

Cinlum connects to user-configured media servers and handles their access tokens and media responses. HTTP server and media URLs remain supported, including discovered servers and hostnames reached through a private VPN. Cinlum does not require HTTPS for all media traffic or restrict HTTP to a static list of LAN addresses. The platform transport exceptions preserve this compatibility; they are not a security boundary.

HTTP does not encrypt credentials, access tokens, or media. Use HTTPS for connections across untrusted networks, or a trusted encrypted VPN to your server. Configure only servers you trust. A server may supply additional artwork and playback URLs, so its trust extends beyond the initially entered address. A future stricter connection policy needs to cover the shared Rust clients and native playback/image loaders together; changing an Apple or Android manifest alone would not provide that policy.

Shared Rust provider/API and download clients reject redirects that change the original scheme, host, or effective port, keeping their authentication headers on that origin. Use the server's canonical address when it redirects elsewhere. External lyric URLs are fetched without the media-server token. This targeted credential policy does not enforce HTTPS or replace the separate transport behavior of native playback and image loaders.

Plex discovery prefers HTTPS and checks the expected machine identifier. Discovery and reconnect check up to eight identities concurrently and continue through later batches for up to nine seconds per list. For metadata, Cinlum first tries the saved base if it passes the route and identity checks, even when it uses HTTP. HTTPS takes priority among alternatives. Cinlum does not immediately resend a failed history write on another route. After a direct file fails, Cinlum checks other advertised routes in preference order. Only identity checks run in parallel. If no advertised route serves the file, a linked account can try a temporary numeric HTTP address. A fresh Plex account response must permit HTTP and confirm the same server, local non-relay connection, private IPv4 address and port as the saved `plex.direct` address. Cinlum rechecks the linked member and server credentials before probing the file and before returning the session. A linked HTTP file probe holds a shared lock for the local profile during the request. A concurrent local relink, disconnect or profile deletion can require a retry after the probe finishes. Cinlum never saves this generated address as a server route.

If Plex separately advertises the numeric address alongside the matching `plex.direct` name, Cinlum can also use it for metadata when it is the saved base or ordinary routes fail. Each such request, including each library page and direct file fallback, requires a fresh listing that still advertises the address and permits HTTP, followed by a matching machine identity check. Desktop subtitle refresh checks the original playback route again when it differs from the verified metadata route. If the original route becomes unavailable, relative subtitle URLs can use the route that just returned the same title and edition. Absolute subtitle URLs stay unchanged.

On Plex servers linked through account discovery, playback progress, watched changes, terminating sessions, scanning libraries, emptying trash, running maintenance, editing metadata and installing subtitles require a verified HTTPS route. If none is available, Cinlum stops before sending the change. Resume checkpoints and manual watched or unwatched changes stay queued until HTTPS is available for that account. A newer manual choice can replace one that has not been sent. Once delivery starts, a redirect or an unconfirmed proxy error leaves that choice queued ahead of older progress. A response over HTTP cannot acknowledge or discard those records. These operations never use the temporary numeric fallback. Manually configured servers retain their configured transport. Disconnect a linked server before registering it manually under the same ID. Cinlum uses the stored account link to distinguish them from linked servers, regardless of the server ID.

HTTP is unencrypted. Set **Secure connections** to **Required** before starting playback to prevent new numeric fallbacks. Restart active playback after changing that setting. Refresh the linked account to replace saved addresses advertised by Plex.

Android playback scopes provider headers to the active stream's scheme, host and effective port on each HTTP exchange, including HLS resources and redirects. A recovered Plex file can use a different route from the original HLS transcoder. Switching to HLS uses the transcoder origin supplied by Cinlum core. External subtitles receive no provider headers. Exact subtitle URLs from the direct file route can retain their own query credentials. The player rejects URLs that copy a provider token into a query value on an unrelated origin and does not follow redirects between HTTP and HTTPS.

The optional developer debug bridge is excluded from production packages.

Pull-request CI uses read-only repository tokens and no release secrets. Release signing credentials are restricted to scheduled or manually dispatched release jobs using reviewed main history. Stable promotion is always manual and validates a published nightly's exact commit, manifest, and complete asset set. All released assets identify their source commit and include SHA-256 checksums. The standard build attestation identifies the release workflow revision; an additional signed Cinlum release predicate identifies the selected application commit and source nightly. Third-party runtime components, including a separately installed desktop libmpv, must be updated by their own package manager or distribution process.

## Dependency checks

Required CI checks Cargo's lockfile against RustSec and every resolved Android Maven version against OSV. The Android audit includes release and test dependencies and sends only public package coordinates and exact versions. A separate Gradle check verifies that the committed inventory matches the actual locked dependency graph. A vulnerability finding, inventory mismatch, or incomplete advisory query blocks the gate. Scheduled weekly scans check for newly published advisories.

These checks use the advisories known to their databases at the time of the run. Unmaintained Rust dependencies are reported as warnings for upstream review. See [CI coverage](docs/CI.md) for the complete build and test matrix.
