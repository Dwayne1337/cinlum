# Security policy

## Reporting a vulnerability

Use [GitHub private vulnerability reporting](https://github.com/Dwayne1337/cinlum/security/advisories/new) when it is available. If that entry point is not enabled, open an issue asking for a private reporting channel without including exploit details, credentials, personal server URLs, or user data.

Include the affected Cinlum version, platform, impact, and the minimum information needed to understand the issue. Do not test against another person's server or account.

## Supported versions

Security fixes target the latest stable version on main. Nightly builds are development snapshots and can contain regressions. Use the latest stable release for ordinary use.

## Trust boundaries

Cinlum connects to user-configured media servers and handles their access tokens and media responses. HTTP server and media URLs remain supported, including discovered servers and hostnames reached through a private VPN. Cinlum does not enforce HTTPS or restrict HTTP to a static list of LAN addresses. The platform transport exceptions preserve this compatibility; they are not a security boundary.

HTTP does not encrypt credentials, access tokens, or media. Use HTTPS for connections across untrusted networks, or a trusted encrypted VPN to your server. Configure only servers you trust. A server may supply additional artwork and playback URLs, so its trust extends beyond the initially entered address. A future stricter connection policy needs to cover the shared Rust clients and native playback/image loaders together; changing an Apple or Android manifest alone would not provide that policy.

Shared Rust provider/API and download clients reject redirects that change the original scheme, host, or effective port, keeping their authentication headers on that origin. Use the server's canonical address when it redirects elsewhere. External lyric URLs are fetched without the media-server token. This targeted credential policy does not enforce HTTPS or replace the separate transport behavior of native playback and image loaders.

During Plex discovery, Cinlum can try a numeric HTTP address when a local `plex.direct` hostname is unavailable. Plex must explicitly permit HTTP and list the same private IPv4 address and port for a local, non-relay connection. Set **Secure connections** to **Required** on the Plex server to prevent this fallback on discovery. HTTP remains unencrypted. Cinlum checks the Plex machine identifier before using an alternate route for playback.

Android playback scopes provider headers to the original stream's scheme, host and effective port. This applies to each HTTP exchange, including HLS resources and redirects. External subtitle requests remain independent. Other origins can still serve media using their own signed URLs. The player rejects URLs that copy a provider token into a query value on a different origin and does not follow redirects between HTTP and HTTPS.

The optional developer debug bridge is excluded from production packages.

Pull-request CI uses read-only repository tokens and no release secrets. Release signing credentials are restricted to scheduled or manually dispatched release jobs using reviewed main history. Stable promotion is always manual and validates a published nightly's exact commit, manifest, and complete asset set. All released assets identify their source commit and include SHA-256 checksums. The standard build attestation identifies the release workflow revision; an additional signed Cinlum release predicate identifies the selected application commit and source nightly. Third-party runtime components, including a separately installed desktop libmpv, must be updated by their own package manager or distribution process.

## Dependency checks

Required CI checks Cargo's lockfile against RustSec and every resolved Android Maven version against OSV. The Android audit includes release and test dependencies and sends only public package coordinates and exact versions. A separate Gradle check verifies that the committed inventory matches the actual locked dependency graph. A vulnerability finding, inventory mismatch, or incomplete advisory query blocks the gate. Scheduled weekly scans check for newly published advisories.

These checks use the advisories known to their databases at the time of the run. Unmaintained Rust dependencies are reported as warnings for upstream review. See [CI coverage](docs/CI.md) for the complete build and test matrix.
