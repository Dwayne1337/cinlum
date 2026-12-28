import AudioToolbox
import Combine
import Foundation
import MediaPlayer

enum PlaybackFixtures {
    @MainActor
    private static func waitForWriter(_ name: String, ready: () -> Bool) async throws {
        for _ in 0..<200 {
            if ready() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        fatalError("Timed out waiting for \(name) to reach its write closure")
    }

    @MainActor
    static func checkMusicHandoff(_ music: MusicPlayerEngine) async throws {
        guard let track = music.currentTrack, let edition = music.offlineSession else {
            fatalError("Expected the configured offline track")
        }
        precondition(music.isPlaying)
        music.yieldToVideo()
        precondition(!music.isPlaying && music.currentTrack == track)
        music.releaseVideoTransport()
        music.repeatMode = .one
        music.nextTrack()
        precondition(music.isPlaying && music.currentTimeMs == 0)
        var resumed = edition
        resumed.resumePositionMs = 5_000
        var replay = edition
        replay.resumePositionMs = 0
        await music.playTracks([track], offline: resumed)
        precondition(music.offlineSession == resumed && music.currentTimeMs >= 5_000)
        // Inject the retiring track's Stop synchronously at the player transition,
        // without relying on the audio hardware clock for the exact position.
        let profile = music.profileID!
        let provider = ProgressOwner(profileId: profile, serverId: track.serverId, account: "offline-fixture")
        let owner = PlaybackOwner(profileID: profile, serverID: track.serverId, itemID: track.id, provider: provider)
        var release: CheckedContinuation<Void, Never>?
        let writer = PlaybackReporter(owner: owner) { _, _, _, state in
            if state == "playing" { await withCheckedContinuation { release = $0 } }
        }
        writer.report(5_000, 30_000, "playing")
        try await waitForWriter("music handoff progress writer") { release != nil }
        var replacement = resumed
        replacement.progressOwner = provider
        let read = PlaybackReporter.beginResumeRead()
        let retirement = music.$isPlaying.filter { !$0 }.prefix(1).sink { _ in
            writer.report(9_000, 30_000, "stopped")
        }
        await music.playTracks([track], offline: replacement, resume: read)
        retirement.cancel()
        replacement.resumePositionMs = 9_000
        precondition(music.offlineSession == replacement && music.currentTimeMs >= 9_000)
        release?.resume()
        await writer.finish()
        replay.progressOwner = provider
        music.repeatMode = .all
        music.nextTrack()
        precondition(music.offlineSession == replay)
        await music.playTracks([track], offline: resumed)
        replay.progressOwner = edition.progressOwner
        music.selectQueueEntry(0)
        precondition(music.offlineSession == replay)
        music.addToQueue(track)
        music.selectQueueEntry(1)
        precondition(music.offlineSession == nil)
        music.repeatMode = .off
        music.showNowPlayingSheet = true
        music.removeFromQueue(at: [1])
        precondition(music.queue == [track] && music.currentIndex == 0 && music.showNowPlayingSheet)
        precondition(!music.isPlaying && music.offlineSession == nil && music.currentTimeMs == 0)
        music.removeFromQueue(at: [0])
        precondition(music.queue.isEmpty && !music.showNowPlayingSheet)
    }

    private static func checkFormatScan() throws {
        for unit in ["versions", "checks"] {
            let empty = FormatScan.summary(passed: 0, total: 0, unit: unit)
            precondition(!empty.status.hasPrefix("Passed") && empty.log.hasPrefix("FAIL"))
            let partial = FormatScan.summary(passed: 1, total: 2, unit: unit)
            precondition(partial.status == "Passed 1 of 2 \(unit)" && partial.log == "complete 1/2")
        }
        var scan = FormatScan()
        scan.advance(count: 12, total: nil)
        scan.advance(count: 5, total: nil)
        precondition(scan.hasMore && scan.offset == 17)
        scan.advance(count: 0, total: nil)
        precondition(!scan.hasMore)

        scan = FormatScan()
        scan.advance(count: 2, total: 4)
        scan.advance(count: 2, total: nil)
        precondition(!scan.hasMore)

        scan = FormatScan()
        func skip() throws {
            for size in [500, 50, 5, 1] {
                precondition(scan.limit == size)
                try scan.retryMalformedPage()
            }
        }
        try skip()
        precondition(scan.offset == 1 && scan.hasMore)
        scan.advance(count: 1, total: nil)
        for _ in 0..<3 { try skip() }
        do {
            try skip()
            fatalError("Malformed inventory pages must terminate the scan")
        } catch let error as URLError {
            precondition(error.code == .cannotParseResponse && scan.offset == 5)
        }
    }

    static func checkMpvStall() {
        var monitor = MpvStallMonitor()
        let start = ContinuousClock.now
        func poll(_ seconds: Int, position: Int64 = 10_000, buffering: Bool = true,
                  playing: Bool = true, ended: Bool = false) -> Bool {
            monitor.timedOut(position: position, buffering: buffering, playing: playing,
                             ended: ended, now: start.advanced(by: .seconds(seconds)))
        }

        precondition(!poll(0, buffering: false))
        precondition(!poll(1))
        precondition(!poll(25))
        precondition(poll(26))
        precondition(!poll(27, position: 11_000))
        precondition(!poll(51, position: 11_000))
        precondition(!poll(52, position: 11_000, playing: false))
        precondition(!poll(100, position: 11_000))
        precondition(!poll(125, position: 11_000, ended: true))
        precondition(!poll(150, position: 11_000))
        precondition(!poll(175, position: 11_000, buffering: false))
        precondition(!poll(200, position: 11_000))
        precondition(poll(225, position: 11_000))
    }

    @MainActor
    static func run() async throws {
        checkMpvStall()
        try checkFormatScan()
        for destination: SidebarDestination in [.library("A::1"), .playlists, .explore, .liveTV, .downloads, .watchTogether] {
            precondition(destination.libraryPath == [destination])
        }
        precondition(SidebarDestination.libraries.libraryPath.isEmpty && SidebarDestination.search.libraryPath.isEmpty)
        for (tab, key): (SidebarDestination, String) in [(.liveTV, "liveTV"), (.discover, "discover"),
                (.explore, "explore"), (.watchlist, "watchlist"), (.search, "search"), (.watchTogether, "watchTogether")] {
            precondition(tab.tvTab(hidden: [key]) == .home && tab.tvTab(hidden: []) == tab)
        }
        precondition(SidebarDestination.downloads.tvTab(hidden: []) == .home)
        precondition(SidebarDestination.library("A::1").tvTab(hidden: []) == .libraries)
        precondition(SidebarDestination.playlists.tvTab(hidden: []) == .libraries)
        precondition(AudioQualityPreset.kbps192.preferredBitRate == 192_000)
        precondition(AudioQualityPreset.original.preferredBitRate == 0)
        precondition(PlaybackOutput.videoOptions(hdr: true)["target-peak"] == nil)
        precondition(PlaybackOutput.videoOptions(hdr: false)["target-peak"] == "100")
        precondition(PlaybackOutput.audioFilter(stereo: true, boost: true, normalize: true) ==
            "lavfi=[aresample=ochl=stereo:clev=1,loudnorm]")
        precondition(PlaybackOutput.audioFilter(stereo: false, boost: true, normalize: false) == nil)
        precondition(PlaybackOutput.audioFilter(stereo: true, boost: false, normalize: true) == "lavfi=[loudnorm]")
        precondition(PlaybackOutput.centerIndex(kAudioChannelLayoutTag_MPEG_5_1_A) == 2)
        precondition(PlaybackOutput.centerIndex(kAudioChannelLayoutTag_AAC_5_1) == 0)
        precondition(PlaybackOutput.centerIndex(kAudioChannelLayoutTag_Stereo) == nil)
        var samples: [Float] = [0.2, 0.1, 0.5, 0, 0, 0, 0, 0, -0.9, 0, 0, 0]
        samples.withUnsafeMutableBufferPointer { PlaybackOutput.boostCenter($0, center: 2, stride: 6) }
        precondition(samples[2] > 0.7 && samples[8] == -1 && samples[0] == 0.2 && samples[1] == 0.1)
        let stream = "http://fixture.invalid/proxy/Audio/1/universal?MediaSourceId=HD%2B1"
        let converted = AudioQualityPreset.kbps128.musicURL(stream, provider: .jellyfin, offline: false)
        precondition(converted.hasPrefix(stream + "&MaxStreamingBitrate=128000"))
        precondition(AudioQualityPreset.kbps320.musicURL(stream, provider: .emby, offline: false).contains("MaxStreamingBitrate=320000"))
        precondition(AudioQualityPreset.original.musicURL(stream, provider: .jellyfin, offline: false) == stream)
        precondition(AudioQualityPreset.kbps128.musicURL(stream, provider: .plex, offline: false) == stream)
        precondition(AudioQualityPreset.kbps128.musicURL(stream, provider: .emby, offline: true) == stream)
        for (preset, size) in [("anime4k_fast", "M"), ("anime4k_hq", "VL")] {
            let passes = ["anime4k/Anime4K_Compute_Statistics.glsl",
                          "anime4k/Anime4K_Restore_CNN_\(size).glsl",
                          "anime4k/Anime4K_Upscale_CNN_x2_\(size).glsl",
                          "anime4k/Anime4K_Clamp_Highlights.glsl"]
            let root = URL(fileURLWithPath: "assets/shaders", isDirectory: true)
            let output = URL(fileURLWithPath: ProcessInfo.processInfo.environment["CINLUM_DATA_DIR"]!, isDirectory: true)
            let path = AppleShaders.paths(for: preset, compute: true, root: root, output: output)
            let shader = output.appendingPathComponent("\(preset).glsl")
            precondition(path == shader.path)
            let actual = try String(contentsOf: shader, encoding: .utf8)
            let expected = try passes.map { try String(contentsOf: root.appendingPathComponent($0), encoding: .utf8) + "\n" }.joined()
            precondition(actual == expected && actual.contains("//!SAVE STATSMAX") && actual.contains("//!BIND STATSMAX"))
            precondition(AppleShaders.paths(for: preset, compute: false, root: root) ==
                passes.map { root.appendingPathComponent($0).path }.joined(separator: ":"))
        }
        precondition(AppleShaders.resources(for: "artcnn", compute: false) == ["artcnn/ArtCNN_C4F16.glsl"])
        precondition(AppleShaders.resources(for: "nvscaler", compute: false) == nil)
        precondition(AppleShaders.resources(for: "nvscaler", compute: true)?.count == 1)
        for transfer: String? in [nil, "unknown", "pq", "hlg", "st2084"] {
            precondition(AppleShaders.mobilePreset("nvscaler", inputGamma: transfer) == "none")
            precondition(AppleShaders.mobilePreset("artcnn", inputGamma: transfer) == "artcnn")
        }
        for transfer in ["bt.1886", "srgb", "gamma2.2"] {
            precondition(AppleShaders.mobilePreset("nvscaler", inputGamma: transfer) == "nvscaler")
        }
        precondition(RequestSeasons.parse("1, 2") == [1, 2])
        precondition(PlaybackDefaults.overlayZoomRange == 0.5...3.0)
        precondition(PlaybackDefaults.zoomPercent(1e100) == 300)
        precondition(PlaybackDefaults.zoomPercent(-1e100) == 50)
        precondition(PlaybackDefaults.zoomPercent(.nan) == 100)
        precondition(PlaybackDefaults.zoomPercent(1.25) == 125)
        for invalid in ["", "1,x", "1,", "-1", "2147483648"] {
            precondition(RequestSeasons.parse(invalid) == nil)
        }
        var dashboard = AdminDashboardSnapshot(serverId: "A", serverName: "A", activeSessions: [],
            activities: [], activitiesLoaded: true, recentHistory: [], libraries: [], shareableSections: [], shareableSectionsLoaded: true,
            sharedServersLoaded: true, users: [], totalHistoryCount: 0, historyLoaded: true)
        precondition(dashboard.canEditLibraryAccess && dashboard.shareableSections.isEmpty)
        dashboard.sharedServersLoaded = false
        precondition(!dashboard.canEditLibraryAccess && dashboard.shareableSectionsLoaded)
        dashboard.sharedServersLoaded = true
        dashboard.shareableSectionsLoaded = false
        precondition(!dashboard.canEditLibraryAccess)

        var scenes = PlaybackScenes()
        let left = UUID(), right = UUID()
        scenes.connect(left)
        scenes.connect(right)
        scenes.present(in: left)
        precondition(scenes.owns(left) && !scenes.owns(right))
        scenes.present(in: right)
        scenes.disconnect(left)
        precondition(!scenes.accepts(left) && scenes.accepts(right) && scenes.owns(right))
        scenes.present(in: nil)
        precondition(!scenes.owns(right) && scenes.accepts(nil))
        var settings = AppState.defaultSettings()
        do {
            var edited = settings
            edited.cacheAhead = .fiveMinutes
            let live = PlaybackOutput.liveMpvOptions(from: settings, to: edited, audioOnly: false)
            precondition(live["cache-secs"] == "300" && live["speed"] == nil && live["audio-delay"] == nil)
            precondition(PlaybackOutput.liveMpvOptions(from: edited, to: settings, audioOnly: true)["cache-secs"] == "3600000")
            edited.subtitleFontSize = settings.subtitleFontSize + 2
            edited.loudnessNormalization = true
            let music = PlaybackOutput.liveMpvOptions(from: settings, to: edited, audioOnly: true)
            precondition(music["sub-font-size"] == nil && music["af"] == "lavfi=[loudnorm]")
            precondition(PlaybackOutput.liveMpvOptions(from: edited, to: settings, audioOnly: false)["af"] == "")
            precondition(PlaybackOutput.liveMpvOptions(from: settings, to: settings, audioOnly: false).isEmpty)
        }
        let presets = settings.playbackDefaults.speedOptions
        precondition(presets.count == 7 && Set(presets).count == 7)
        settings.playbackDefaults.speed = 3
        precondition(settings.playbackDefaults.speedOptions == presets + [3])
        for address in ["http://fixture.invalid/path?query", "http://fixture.invalid/#fragment",
                        "http://user@fixture.invalid", "http://user:pass@fixture.invalid"] {
            settings.seerrAddress = address
            settings.allowsSeerrHTTP = true
            precondition(settings.seerrHTTPAddress == nil && settings.seerrHttpAllowedUrl == nil)
        }
        settings.seerrAddress = " http://fixture.invalid/path "
        precondition(!settings.allowsSeerrHTTP)
        settings.allowsSeerrHTTP = true
        precondition(settings.seerrHttpAllowedUrl == "http://fixture.invalid/path")
        settings.seerrAddress = "http://fixture.invalid/other"
        precondition(settings.seerrHttpAllowedUrl == nil && !settings.allowsSeerrHTTP)
        settings.allowsSeerrHTTP = true
        settings.allowsSeerrHTTP = false
        precondition(settings.seerrHttpAllowedUrl == nil)
        settings.seerrAddress = "http://fixture.invalid/é"
        settings.allowsSeerrHTTP = true
        let composed = settings
        settings.seerrAddress = "http://fixture.invalid/e\u{301}"
        precondition(settings.seerrHttpAllowedUrl == nil && !settings.sameSeerrConfiguration(as: composed))
        settings.seerrHttpAllowedUrl = composed.seerrHttpAllowedUrl
        precondition(!settings.allowsSeerrHTTP)
        settings.seerrAddress = "https://fixture.invalid"
        settings.allowsSeerrHTTP = true
        precondition(!settings.allowsSeerrHTTP && settings.seerrHttpAllowedUrl == nil)
        let protected = UserProfile(id: "target", name: "Guest", avatarUrl: nil, plexHomeUuid: nil,
            isPinProtected: true, isActive: false)
        var collision = protected
        collision.id = "guest"
        collision.name = "Other"
        let link = DeepLinkAction.playItem(serverId: "A", itemId: "1", profile: "GUEST")
        precondition(UserProfile.linkTarget(link.requestedProfile!, profiles: [protected, collision]) == protected)
        precondition(UserProfile.linkTarget("guest", profiles: [protected, collision]) == collision)
        precondition(UserProfile.linkTarget("absent", profiles: [protected]) == nil)
        for mode in ["next", "random"] {
            let action = DeepLinkAction.playByExternalId(mediaType: .movie, tmdb: "42", tvdb: nil,
                imdb: nil, plex: nil, mode: mode, profile: nil)
            precondition((action.playbackOptionError == nil) == (mode == "next"))
        }
        for start in ["live", "beginning"] {
            let action = DeepLinkAction.tuneLiveChannel(channel: "1", serverId: nil, start: start, profile: nil)
            precondition((action.playbackOptionError == nil) == (start == "live"))
        }
        let channels = ["A", "B"].map {
            LiveTvChannel(id: "same", serverId: $0, serverName: $0, number: "1", callSign: "ABC",
                          name: "One", thumbUrl: nil, isFavorite: false, currentProgram: nil, dvrKey: nil, lineupId: nil)
        }
        precondition(channels[0].requiresPlexTune(provider: .plex))
        precondition(!channels[1].requiresPlexTune(provider: .jellyfin))
        let plex = ServerConnection(id: "A", name: "A", serverType: .plex, baseUrl: "", alternateUrls: [],
            accessToken: "", userId: nil, machineId: "fixture", isOwned: true, isOnline: true, profileId: "A")
        precondition(LiveTvChannel.matching("1", server: "B", in: channels, servers: [plex]) == channels[1])
        precondition(LiveTvChannel.matching("abc", server: nil, in: channels, servers: [plex]) == channels[0])
        precondition(LiveTvChannel.matching("same", server: "C", in: channels, servers: [plex]) == nil)
        var firstTuner = channels[0]
        firstTuner.dvrKey = 17
        var secondTuner = firstTuner
        secondTuner.dvrKey = 18
        var otherChannel = firstTuner
        otherChannel.id = "different"
        var otherServer = firstTuner
        otherServer.serverId = "B"
        let ambiguous = [channels[0], otherServer, otherChannel]
        precondition(LiveTvChannel.matching("1", server: nil, in: ambiguous, servers: [plex]) == channels[0])
        let duplicates = ambiguous + [firstTuner, secondTuner]
        for query in ["abc", "same", "1"] {
            precondition(LiveTvChannel.matching(query, server: nil, in: duplicates, servers: [plex]) == firstTuner)
        }
        for provider: ServerType in [.jellyfin, .emby] {
            var server = plex
            server.serverType = provider
            precondition(LiveTvChannel.matching("1", server: "A", in: duplicates, servers: [server]) == channels[0])
        }
        precondition(Set((channels + [firstTuner, secondTuner]).map(\.scopedID)).count == 4)
        let partial = LiveTvLineup(channels: [firstTuner], failedServerIds: ["A", "B"], failedDvrKeys: ["A": [18]], failedLineupIds: [:], failedTuners: [])
        let cached = [firstTuner, secondTuner, channels[1]]
        let merged = partial.retainingFailedChannels(from: cached)
        precondition(merged == cached && partial.retainingFailedChannels(from: merged) == merged)
        var empty = partial
        empty.channels = []
        precondition(empty.retainingFailedChannels(from: cached) == [secondTuner, channels[1]])
        var keyless = channels[0]
        keyless.lineupId = "failed"
        var replaced = keyless
        replaced.lineupId = "healthy"
        empty.failedDvrKeys = ["A": []]
        empty.failedLineupIds = ["A": ["failed"]]
        empty.failedTuners = [LiveTvTuner(serverId: "A", lineupId: "failed", dvrKey: nil)]
        precondition(keyless.scopedID != replaced.scopedID)
        precondition(empty.retainingFailedChannels(from: [keyless, replaced, channels[1]]) == [keyless, channels[1]])
        firstTuner.lineupId = "shared"
        secondTuner.lineupId = "shared"
        let shared = [firstTuner, secondTuner]
        empty.failedDvrKeys = ["A": [17, 18]]
        empty.failedLineupIds = ["A": ["shared"]]
        empty.failedTuners = [17, 18].map { LiveTvTuner(serverId: "A", lineupId: "shared", dvrKey: $0) }
        let retained = empty.retainingFailedChannels(from: shared)
        precondition(retained == shared && empty.retainingFailedChannels(from: retained) == shared)
        empty.failedDvrKeys = ["A": [17]]
        empty.failedTuners.removeLast()
        keyless.lineupId = "shared"
        precondition(empty.retainingFailedChannels(from: retained + [keyless]) == [firstTuner])
        empty.failedTuners = [LiveTvTuner(serverId: "A", lineupId: "other", dvrKey: 19)]
        empty.failedDvrKeys = ["A": [19]]
        empty.failedLineupIds = ["A": ["other"]]
        precondition(empty.retainingFailedChannels(from: retained).isEmpty)
        empty.channels = shared
        precondition(empty.retainingFailedChannels(from: retained) == shared)
        let provider = ProgressOwner(profileId: "A", serverId: "A", account: "fixture")
        let downloads = ["HD", "UHD"].map {
            DownloadItem(id: $0, serverId: "A", itemId: "1", title: "Movie", subtitle: nil, mediaType: .movie,
                thumbUrl: nil, status: .completed, progress: 1, downloadedBytes: 100, totalBytes: 100,
                localPath: "/Media/My \($0).mp4", errorMessage: nil, profileId: "A", versionId: "edition-" + $0,
                durationMs: 120_000, progressOwner: provider)
        }
        let downloadState = AppState(engine: FeedFixtureEngine(noHandle: .init()), settings: settings)
        downloadState.activeProfile = try downloadState.engine.activeProfile()
        var row = downloads[0]
        for status in [DownloadStatus.queued, .downloading, .failed, .paused, .completed] {
            row.status = status
            precondition(row.canPause == (status == .queued || status == .downloading))
        }
        downloadState.downloads = [row]
        precondition(!downloadState.beginDownloadAction(row))
        for status in [DownloadStatus.failed, .paused] {
            row.status = status
            downloadState.downloads = [row]
            precondition(downloadState.beginDownloadAction(row))
            precondition(downloadState.pendingDownloads.contains(row.id) && !downloadState.beginDownloadAction(row))
            downloadState.finishDownloadAction(row)
            precondition(downloadState.pendingDownloads.isEmpty)
        }
        downloadState.downloads = []
        precondition(!downloadState.beginDownloadAction(row))
        let offline = DownloadItem.offlineSession(id: "UHD", profile: "A", rows: downloads, resume: { owner, item in
            precondition(owner == provider && item == downloads[1].itemId)
            return 45_000
        }) { _ in true }
        precondition(offline?.1.resumePositionMs == 45_000)
        precondition(offline?.1.progressOwner == provider && offline?.1.versionId == "edition-UHD")
        precondition(offline?.0.durationMs == 120_000)
        precondition(offline?.1.shareableVersion == "edition-UHD")
        var legacy = downloads[0]
        legacy.progressOwner = nil
        legacy.versionId = nil
        legacy.durationMs = 0
        let old = DownloadItem.offlineSession(id: legacy.id, profile: "A", rows: [legacy],
            resume: { _, _ in fatalError("Ownerless playback cannot read history") }) { _ in true }
        precondition(old?.1.resumePositionMs == 0)
        precondition(old != nil && old?.1.shareableVersion == nil)
        precondition(offline?.1.streamUrl == "file:///Media/My%20UHD.mp4" && offline?.1.isOffline == true)
        precondition(DownloadItem.offlineSession(id: "UHD", profile: "B", rows: downloads) { _ in true } == nil)
        precondition(DownloadItem.offlineSession(id: "UHD", profile: "A", rows: downloads) { _ in false } == nil)
        func action(_ command: String, playing: Bool = false) -> CompanionAction? {
            CompanionAction.resolve(command, playing: playing, position: 2_000, duration: 9_000)
        }
        precondition(action("play") == .toggle && action("play", playing: true) == nil)
        precondition(action("pause", playing: true) == .toggle && action("pause") == nil)
        precondition(action("toggle") == .toggle && action("stop") == nil)
        precondition(action("seek_forward") == .seek(9_000) && action("seek_backward") == .seek(0))
        precondition(localTarget(10_000, offset: 3000, duration: 90_000) == 13_000)
        precondition(localTarget(.max, offset: 1, duration: 20_000) == 20_000)
        // Companion Play can arrive after AVFoundation becomes ready but
        // before track restoration. Autoplay speed changes share the same gate.
        var playing = false
        var speed = 1.0
        func transport(opened: Bool, ready: Bool = true, seeking: Bool = false) -> AVTransportIntent {
            AVTransportIntent(opened: opened, ready: ready, seeking: seeking, playing: playing, speed: speed)
        }
        if CompanionAction.resolve("play", playing: playing, position: 0, duration: 100) == .toggle {
            playing.toggle()
        }
        precondition(playing && transport(opened: false) == .waiting)
        speed = 1.75
        precondition(transport(opened: false) == .waiting)
        precondition(transport(opened: true, ready: false) == .waiting)
        precondition(transport(opened: true, seeking: true) == .waiting)
        precondition(transport(opened: true) == .play(1.75))
        playing = false
        precondition(transport(opened: false) == .waiting && transport(opened: true) == .pause)

        let english = NativeTrack(key: "en", language: "en-US", forced: false)
        let german = NativeTrack(key: "de", language: "de", forced: false)
        let streamEN = MediaStream(id: "main", index: 4, kind: .audio, codec: "aac", displayTitle: "English",
            language: nil, languageCode: "eng", isDefault: false, isForced: false, isSelected: false, isExternal: false,
            externalUrl: nil, bitrate: nil, channels: nil, width: nil, height: nil)
        var commentary = streamEN
        commentary.id = "commentary"
        var mainAudio = streamEN
        mainAudio.isDefault = true
        commentary.isSelected = true
        let tracks = [mainAudio, commentary]
        precondition(PlaybackOutput.trackOptions(audio: tracks, audioOnly: true, audioDelayMs: 250) ==
            ["vid": "no", "aid": "2", "audio-delay": "0.25"])
        precondition(PlaybackOutput.trackOptions(audio: tracks, audioOnly: false, audioDelayMs: -250) ==
            ["aid": "2", "audio-delay": "-0.25"])
        let streamURL = "https://plex.invalid/part?X-Plex-Token=fixture"
        let token = KeyValue(key: "X-PLEX-Token", value: "fixture")
        let otherHeader = KeyValue(key: "Accept", value: "*/*")
        precondition(PlaybackOutput.mpvHeaders([token, otherHeader], stream: streamURL) == [otherHeader])
        precondition(PlaybackOutput.mpvHeaders([token], stream: "https://plex.invalid/part") == [token])
        let originalSub = "https://subtitle.invalid/original"
        let replacementSub = ["sub-add", "https://subtitle.invalid/new", "select"]
        let embedded = ["set", "sid", "2"]
        let off = ["set", "sid", "no"]
        let startupSub = ["sub-add", originalSub, "select"]
        for choice in [off, embedded, replacementSub] {
            let subtitles = MpvStartupSubtitle()
            var submissions = [([String], UInt64)]()
            var selected = embedded
            var failures = 0
            func submit(_ command: [String], _ reply: UInt64) -> Bool {
                submissions.append((command, reply))
                return true
            }
            func select(_ command: [String]) {
                subtitles.select(command, submit: submit) { success in
                    if success { selected = command } else { failures += 1 }
                }
            }
            select(startupSub)
            select(choice)
            precondition(submissions.isEmpty)
            subtitles.fileLoaded(submit: submit)
            subtitles.fileLoaded(submit: submit)
            precondition(submissions.count == 1 && submissions[0].0 == choice && submissions[0].1 > 1)
            precondition(selected == embedded)
            subtitles.finish(reply: submissions[0].1, success: true, submit: submit)
            precondition(selected == choice)
            select(startupSub)
            select(replacementSub)
            precondition(submissions.count == 2 && submissions[1].0 == startupSub)
            subtitles.finish(reply: submissions[0].1, success: false, submit: submit)
            precondition(submissions.count == 2 && failures == 0)
            subtitles.finish(reply: submissions[1].1, success: true, submit: submit)
            precondition(selected == startupSub && submissions.count == 3 && submissions[2].0 == replacementSub)
            subtitles.finish(reply: submissions[2].1, success: false, submit: submit)
            subtitles.finish(reply: submissions[2].1, success: true, submit: submit)
            precondition(selected == startupSub && failures == 1)
            subtitles.select(startupSub, submit: { _, _ in false }) { success in
                if success { selected = startupSub } else { failures += 1 }
            }
            precondition(selected == startupSub && failures == 2)
            select(off)
            select(embedded)
            select(replacementSub)
            subtitles.finish(reply: submissions[3].1, success: true) { _, _ in false }
            precondition(selected == off && failures == 4 && submissions.count == 4)
            select(embedded)
            subtitles.finish(reply: submissions[4].1, success: true, submit: submit)
            precondition(selected == embedded && failures == 4)
        }
        var pending = MpvStartupSubtitle()
        pending.select(replacementSub, submit: { _, _ in fatalError() }) { _ in fatalError() }
        pending = MpvStartupSubtitle()
        pending.fileLoaded { _, _ in fatalError() }
        var sleep = PlaybackSleepTimer(minutes: 0)
        precondition(sleep.expireAtEnd() && sleep.minutes == nil && sleep.expired)
        sleep.expired = false
        precondition(!sleep.expireAtEnd() && !sleep.expired)
        sleep.minutes = 2
        precondition(!sleep.expireAtEnd() && sleep.minutes == 2)
        var startup = MpvStartupSeek()
        let seek = ["seek", "9", "absolute"]
        precondition(!startup.deferIfLoading(["loadfile", "fixture"], ready: false))
        precondition(startup.deferIfLoading(["seek", "4", "absolute"], ready: false))
        precondition(startup.deferIfLoading(seek, ready: false))
        precondition(startup.take() == seek && startup.take() == nil)
        precondition(!startup.deferIfLoading(seek, ready: true))
        precondition(startup.deferIfLoading(seek, ready: false))
        startup = MpvStartupSeek()
        precondition(startup.take() == nil)
        precondition(NativeTrack.identities([german, english], streams: [streamEN]) == ["av-option:de", "main"])
        precondition(NativeTrack.identities([english], streams: [streamEN, commentary]) == ["av-option:en"])
        precondition(NativeTrack.identities([english, english], streams: [streamEN]) == [nil, nil])
        // With per-title persistence disabled, a subtitle reload can reorder,
        // temporarily omit, then expose the chosen audio again.
        let original = NativeTrack.identities([english, german], streams: [streamEN])
        let chosen = original[1]
        let reordered = NativeTrack.identities([german, english], streams: [streamEN])
        precondition(NativeTrack.selectionIndex(in: reordered, sessionID: chosen, savedID: nil) == 0)
        precondition(NativeTrack.selectionIndex(in: ["main"], sessionID: chosen, savedID: nil) == nil)
        precondition(NativeTrack.selectionIndex(in: original, sessionID: chosen, savedID: nil) == 1)
        precondition(NativeTrack.selectionIndex(in: original, sessionID: chosen, savedID: "main") == 1)
        precondition(NativeTrack.selectionIndex(in: original, savedID: "main") == 0)
        precondition(NativeTrack.selectionIndex(in: original, savedID: nil) == nil)
        commentary.isExternal = true
        precondition(NativeTrack.identities([english], streams: [streamEN, commentary]) == ["main"])
        let external = ExternalIds(tmdb: "42", tvdb: nil, imdb: nil, plexGuid: "plex://movie/example")
        var catalog = CatalogItem(id: "42", source: .seerr, mediaType: .movie, title: "Movie", year: nil,
            summary: nil, posterUrl: nil, backdropUrl: nil, rating: nil, externalIds: external, inWatchlist: false,
            seerrStatus: nil, matchedLocalItems: [])
        var candidate = catalog
        for invalid in ["0", "-1", "abc", ""] {
            candidate.externalIds.tmdb = invalid
            precondition(candidate.requestTMDBID == 42)
            candidate.source = .plexDiscover
            precondition(candidate.requestTMDBID == nil)
            candidate.source = .seerr
        }
        candidate.id = "0"
        precondition(candidate.requestTMDBID == nil && catalog.requestTMDBID == 42)
        precondition(WatchlistAction(feed: nil, key: "42") == .refresh)
        var feed = ExploreResult(rows: [], configured: true, failedRowIds: [])
        precondition(feed.isSavedOnPlex("42") == false)
        precondition(WatchlistAction(feed: feed, key: "42") == .add)
        feed.failedRowIds = ["plex-watchlist"]
        precondition(feed.isSavedOnPlex("42") == nil && !feed.suggestionsFailed)
        precondition(WatchlistAction(feed: feed, key: "42") == .refresh)
        feed.failedRowIds = ["plex-trending"]
        feed.rows = [CatalogRow(id: "plex-watchlist", title: "Saved", source: .plexDiscover, items: [catalog])]
        precondition(feed.isSavedOnPlex("42") == true && feed.isSavedOnPlex("7") == false)
        precondition(WatchlistAction(feed: feed, key: "42") == .remove)
        precondition(WatchlistAction(feed: feed, key: "7") == .add)
        precondition(feed.suggestionRows.isEmpty && feed.suggestionsFailed)
        feed.rows.append(CatalogRow(id: "trending", title: "Trending", source: .seerr, items: [catalog]))
        precondition(feed.suggestionRows.map(\.id) == ["trending"])
        let card = CatalogCard(item: catalog)
        catalog.mediaType = .show
        precondition(CatalogCard(item: catalog).id != card.id && catalog.id == card.item.id)
        var movie = MediaItem(libraryTitle: nil, id: "local", serverId: "A", serverName: "Local",
            serverType: .plex, mediaType: .movie, title: "Movie", sortTitle: nil, subtitle: nil, summary: nil,
            tagline: nil, year: 2020, contentRating: nil, rating: nil, audienceRating: nil, durationMs: 100_000,
            viewOffsetMs: 0, isWatched: false, isFavorite: false, thumbUrl: nil, artUrl: nil, squareArtUrl: nil, clearLogoUrl: nil,
            parentId: nil, parentTitle: nil, grandparentId: nil, grandparentTitle: nil, indexNumber: nil,
            parentIndexNumber: nil, childCount: nil, leafCount: nil, viewedLeafCount: nil, studio: nil, genres: [],
            badges: .init(resolution: nil, isHdr: false, isDolbyVision: false, audioCodec: nil,
                audioChannels: nil, isAtmos: false), externalIds: external, addedAt: nil, alternateCopies: [])
        let cappedPage = LibraryPage(items: Array(repeating: movie, count: 30), totalCount: nil)
        precondition(cappedPage.nextOffset(after: 0) == 30)
        precondition(cappedPage.nextOffset(after: 30) == 60)
        precondition(LibraryPage(items: [], totalCount: nil).nextOffset(after: 60) == nil)
        let duplicatePage = LibraryPage(items: [movie, movie], totalCount: 6)
        let entries = duplicatePage.items.enumerated().map { DetailEntry(position: $0.offset, item: $0.element) }
        precondition(entries[0].id != entries[1].id && entries[0].item == entries[1].item)
        precondition(duplicatePage.nextOffset(after: 2) == 4)
        precondition(duplicatePage.nextOffset(after: 4) == nil)
        precondition(duplicatePage.nextOffset(after: .max) == nil)
        precondition(LibraryPage(items: [], totalCount: 6).nextOffset(after: 2) == nil)
        let visible = ["A", "C", "D", "E"]
        let saved = ["A", "B", "C", "D"]
        precondition(saved.swapping("D", with: "C", visible: visible) == ["A", "B", "D", "C", "E"])
        precondition(saved.swapping("E", with: "D", visible: visible) == ["A", "B", "C", "E", "D"])
        precondition(saved.replacingOrder(of: visible, with: ["E", "A", "C", "D"]) == ["E", "B", "A", "C", "D"])
        let mixedOrder = ["shortcut:home", "server::1", "shortcut:search"]
        precondition(mixedOrder.replacingOrder(of: ["shortcut:home", "shortcut:search"],
            with: ["shortcut:search", "shortcut:home"]) == ["shortcut:search", "server::1", "shortcut:home"])
        let blank = try MetadataEditPayload.editedYear(" ", previous: nil)
        let replacement = try MetadataEditPayload.editedYear(" 2026 ", previous: 2020)
        precondition(blank == nil && replacement == 2026)
        do {
            _ = try MetadataEditPayload.editedYear(" ", previous: 2020)
            fatalError("Clearing a populated year cannot be encoded")
        } catch CinlumError.InvalidInput { }
        var opened = movie
        opened.contentRating = "PG"
        opened.genres = ["Documentary"]
        let summaryEdit = try MetadataEditFields.changes(to: opened, title: opened.title, summary: "New summary",
                                                         tagline: "", year: "2020")!
        precondition(summaryEdit == MetadataEditFields(title: nil, sortTitle: nil, summary: "New summary",
            tagline: nil, year: nil, contentRating: nil, genres: nil))
        let titleEdit = try MetadataEditFields.changes(to: opened, title: "Edited", summary: "", tagline: "", year: "2021")
        precondition(titleEdit?.title == "Edited" && titleEdit?.year == 2021 && titleEdit?.summary == nil)
        let unchanged = try MetadataEditFields.changes(to: opened, title: opened.title, summary: "", tagline: "", year: "2020")
        precondition(unchanged == nil)
        var preview = movie
        preview.alternateCopies = [ServerCopyRef(libraryTitle: nil, serverId: "Z", serverName: "Z",
            itemId: movie.id, resolution: nil)]
        var otherCopy = movie
        otherCopy.serverId = "Y"
        let copies = PlaybackVersion.copyReferences(item: movie, preview: preview, matches: [preview, otherCopy, otherCopy])
        precondition(copies.map(\.serverId) == ["Z", "Y"])
        let copyEngine = FeedFixtureEngine(noHandle: .init())
        let missingCopies = await PlaybackVersion.otherCopies(of: movie, preview: preview, engine: copyEngine)
        precondition(missingCopies.authoritative && missingCopies.details.isEmpty &&
                     missingCopies.failed == Set(preview.alternateCopies.map(\.scopedID)))
        var copyDetail = MediaDetail(item: movie, versions: [], chapters: [], markers: [], cast: [],
            directors: [], extras: [], related: [], children: [], trackerScores: [])
        preview.alternateCopies[0].libraryTitle = "Other Library"
        copyDetail.item.serverId = "Z"
        await copyEngine.responses.setPlayback(PreparedPlayback(detail: copyDetail, session: offline!.1))
        let validCopy = await PlaybackVersion.otherCopies(of: movie, preview: preview, engine: copyEngine)
        precondition(validCopy.details.first?.item.libraryTitle == "Other Library" && validCopy.failed.isEmpty)
        var stored = DetailSources()
        let read = stored.begin()
        stored.replaceCopies(validCopy, primary: movie.scopedID, request: read)
        for (server, id) in [("A", movie.id), ("Z", "wrong")] {
            copyDetail.item.serverId = server
            copyDetail.item.id = id
            await copyEngine.responses.setPlayback(PreparedPlayback(detail: copyDetail, session: offline!.1))
            let mismatch = await PlaybackVersion.otherCopies(of: movie, preview: preview, engine: copyEngine)
            precondition(mismatch.failed == [preview.alternateCopies[0].scopedID] && mismatch.details.isEmpty)
            let refresh = stored.begin()
            stored.replaceCopies(mismatch, primary: movie.scopedID, request: refresh)
            precondition(stored.values == validCopy.details)
        }
        var partialMovie = movie
        partialMovie.id = "partial"
        let partialLookup = await PlaybackVersion.otherCopies(of: partialMovie, preview: nil, engine: copyEngine)
        precondition(!partialLookup.authoritative)
        let music = MusicPlayerEngine()
        var track = movie
        track.mediaType = .track
        try await checkFeeds(channel: channels[0], track: track, offline: offline!.1)
        var publications = [[String: Any]?]()
        let paused = MusicPlayerEngine { publications.append($0) }
        paused.queue = [track]
        paused.seek(toMs: 1_000)
        precondition(publications.count == 1 && publications[0]?[MPMediaItemPropertyTitle] as? String == track.title)
        paused.yieldToVideo()
        precondition(publications.count == 2 && publications[1] == nil)
        paused.seek(toMs: 2_000)
        precondition(publications.count == 2)
        paused.releaseVideoTransport()
        precondition(publications.count == 3 && publications[2]?[MPNowPlayingInfoPropertyElapsedPlaybackTime] as? Double == 2)
        precondition(publications[2]?[MPNowPlayingInfoPropertyPlaybackRate] as? Double == 0)
        var other = track
        other.id = "other"
        music.queue = [other, track, track, other]
        music.currentIndex = 2
        music.removeFromQueue(at: IndexSet(integer: 0))
        precondition(music.currentIndex == 1 && music.currentTrack == track)
        music.moveInQueue(from: IndexSet(integer: 1), to: 3)
        precondition(music.currentIndex == 2 && music.currentTrack == track)
        music.moveInQueue(from: IndexSet([0, 1]), to: 3)
        precondition(music.currentIndex == 0 && music.currentTrack == track)
        music.removeFromQueue(at: IndexSet([0, 1]))
        precondition(music.currentIndex == 0 && music.currentTrack == other)
        music.removeFromQueue(at: IndexSet(integer: 0))
        precondition(music.currentTrack == nil && !music.isPlaying)
        music.queue = [other, track]
        music.currentIndex = 1
        music.isPlaying = true
        music.showNowPlayingSheet = true
        music.removeFromQueue(at: [1])
        precondition(music.currentTrack == other && music.showNowPlayingSheet && !music.isPlaying)
        music.removeFromQueue(at: [0])
        precondition(music.queue.isEmpty && !music.showNowPlayingSheet)

        var room = WatchTogetherRoomState(roomCode: "Room", formattedCode: "Room", relayName: "Relay", relayUrl: "",
            selfPeerId: "guest", isConnected: true, isHost: false, canControl: false, sharedControl: false,
            isLocked: false, phase: "paused", playbackRate: 1, localOffsetMs: 0, rttMs: nil, participants: [],
            mediaEpoch: 1, currentKind: "movie", currentSeriesTitle: nil, currentSeason: nil, currentEpisode: nil,
            cinlumVersionId: "hd", currentTitle: "Movie", currentYear: 2020, currentDurationMs: 100_000,
            currentExternalIds: external, cinlumServerId: "B", cinlumItemId: "remote", isPlaying: false, positionMs: 0)
        precondition(movie.plexDiscoverKey == "example" && room.bestCopy(in: [movie]) == movie)
        for kind: String? in ["movie", nil] {
            var host = room
            host.currentKind = kind
            host.currentYear = nil
            var candidate = movie
            candidate.year = nil
            precondition(host.bestCopy(in: [candidate]) == candidate, "Verified external IDs need no year")
            host.currentExternalIds = nil
            precondition(host.bestCopy(in: [candidate]) == nil && host.bestCopy(in: [movie]) == nil)
            host.currentYear = 2020
            precondition(host.bestCopy(in: [candidate]) == nil && host.bestCopy(in: [movie]) == movie)
            candidate.year = 1999
            precondition(host.bestCopy(in: [candidate]) == nil)
            for year: Int32 in [0, -1] {
                host.currentYear = year
                candidate.year = year
                precondition(host.bestCopy(in: [candidate]) == nil)
            }
        }
        checkWatchedResults(movie)
        try await checkDetailActions(movie, session: offline!.1)
        checkIncludedWatchChanges(movie)
        try await checkSubtitleRefresh(movie, stream: streamEN, session: offline!.1)
        try await checkDeferredRoomOffset(room: room, movie: movie, session: offline!.1)
        try await checkRoomFallback(room: room, movie: movie, session: offline!.1)
        try await checkPublication(room: room, movie: movie, session: offline!.1)
        var legacyRoom = room
        legacyRoom.currentKind = nil
        legacyRoom.currentExternalIds?.plexGuid = nil
        var episode = movie
        episode.mediaType = .episode
        episode.parentIndexNumber = 2
        episode.indexNumber = 3
        episode.grandparentTitle = "Series"
        legacyRoom.currentSeriesTitle = "Series"
        legacyRoom.currentSeason = 2
        legacyRoom.currentEpisode = 3
        precondition(legacyRoom.bestCopy(in: [movie, episode]) == episode)
        precondition(!legacyRoom.matches(movie, allowTitle: true))
        legacyRoom.currentTitle = "Other"
        precondition(legacyRoom.bestCopy(in: [movie, episode]) == nil)
        let epoch = RoomEpoch(room)
        precondition(RoomPlayerPhase(opened: false, buffering: false, failed: false).status.player == "idle")
        precondition(RoomPlayerPhase(opened: true, buffering: true, failed: false).status.player == "idle")
        precondition(RoomPlayerPhase(opened: true, buffering: false, failed: false).status.player == "ready")
        let failed = RoomPlayerPhase(opened: true, buffering: false, failed: true).status
        precondition(failed.player == "idle" && failed.match == "unavailable")
        precondition(VideoAuthority(nil).permitsAutomaticSkip(matched: nil))
        room.relayUrl = "ws://different.invalid"
        precondition(!epoch.isCurrent(room))
        room.relayUrl = ""
        precondition(VideoAuthority(nil).permitsAdvance && !VideoAuthority(room).permitsAdvance)
        precondition(CompanionAction.permitsTransport(in: nil) { _ in false })
        let follower = RoomTransport(room) { _ in true }
        precondition(!follower.permitsChanges && follower.followsUpdates(sleepExpired: false))
        precondition(!follower.followsUpdates(sleepExpired: true))
        let personal = RoomTransport(room) { _ in false }
        precondition(personal.permitsChanges && !personal.followsUpdates(sleepExpired: false))
        precondition(!CompanionAction.permitsTransport(in: room) { _ in true })
        room.canControl = true
        room.sharedControl = true
        let controller = RoomTransport(room) { _ in true }
        precondition(controller.permitsChanges && !controller.followsUpdates(sleepExpired: true))
        precondition(CompanionAction.permitsTransport(in: room) { epoch.isCurrent($0) })
        precondition(!CompanionAction.permitsTransport(in: room) { _ in false })
        precondition(!VideoAuthority(room).permitsAdvance)
        precondition(!VideoAuthority(room).permitsAutomaticSkip(matched: epoch))
        room.isHost = true
        let video = UUID()
        var publication = RoomPublication(epoch: epoch, video: video)
        precondition(!publication.beginAttempt(room: room, currentVideo: UUID(), polling: false))
        precondition(publication.beginAttempt(room: room, currentVideo: video, polling: false))
        precondition(!publication.beginAttempt(room: room, currentVideo: video, polling: false))
        var changed = room
        changed.mediaEpoch += 1
        precondition(!publication.beginAttempt(room: changed, currentVideo: video, polling: true))
        for _ in 0..<3 {
            precondition(publication.beginAttempt(room: room, currentVideo: video, polling: true))
        }
        precondition(publication.exhausted && !publication.beginAttempt(room: room, currentVideo: video, polling: true))
        precondition(VideoAuthority(room).permitsAdvance)
        precondition(VideoAuthority(room).permitsAutomaticSkip(matched: epoch))
        precondition(!VideoAuthority(room).permitsAutomaticSkip(matched: nil))
        room.isHost = false
        room.isConnected = false
        precondition(!epoch.isCurrent(room))
        room.isConnected = true
        room.roomCode = "Another"
        precondition(!epoch.isCurrent(room))
        room.roomCode = "Room"
        room.positionMs = 500
        room.localOffsetMs = 250
        room.playbackRate = 1.5
        let start = RoomPlaybackStart(room, duration: 100_000)
        precondition(start.position == 750 && !start.playing && start.rate == 1.5)
        var liveRoom = room
        liveRoom.isPlaying = true
        var pendingRoom = PendingRoomStart { RoomPlaybackStart(liveRoom, duration: 100_000) }
        precondition(pendingRoom.resolve()?.playing == true)
        pendingRoom.selectedRate = 1.75
        liveRoom.positionMs = 42_000
        liveRoom.isPlaying = false
        let pausedStart = pendingRoom.resolve()!
        precondition(pausedStart.position == 42_250 && !pausedStart.playing && pausedStart.rate == 1.75)
        precondition(AVTransportIntent(opened: true, ready: true, seeking: false,
            playing: pausedStart.playing, speed: pausedStart.rate) == .pause)
        liveRoom.isPlaying = true
        liveRoom.positionMs = 0
        liveRoom.localOffsetMs = 0
        let resumedStart = pendingRoom.resolve()!
        precondition(resumedStart.position == 0 && resumedStart.playing && resumedStart.rate == 1.75)
        precondition(epoch.isCurrent(room))
        room.cinlumVersionId = "sd"
        precondition(!epoch.isCurrent(room))
        room.cinlumVersionId = "hd"
        room.mediaEpoch += 1
        room.currentExternalIds?.tmdb = "43"
        precondition(RoomEpoch(room) != epoch && room.bestCopy(in: [movie]) == nil)
        room.currentExternalIds = nil
        precondition(room.bestCopy(in: [movie, movie]) == nil && room.bestCopy(in: [movie]) == movie)
        room.cinlumServerId = "A"
        room.cinlumItemId = "local"
        precondition(!room.matches(movie, version: "sd") && room.matches(movie, version: "hd"))
        room.currentKind = "video"
        precondition(room.matches(movie, version: "hd"))
        room.cinlumItemId = "other"
        precondition(room.bestCopy(in: [movie]) == nil)
        room.cinlumItemId = "local"
        room.currentKind = "episode"
        room.currentEpisode = 1
        movie.mediaType = .episode
        movie.indexNumber = 2
        precondition(!room.matches(movie))
        movie.indexNumber = nil
        room.currentSeason = 3
        room.currentSeriesTitle = "Series"
        precondition(room.matches(movie, version: "hd"))
        precondition(!room.matches(movie, version: "sd"))
        room.cinlumItemId = "other"
        precondition(!room.matches(movie, version: "hd", allowTitle: true))
        let profile = "A"
        let owner = PlaybackOwner(profileID: profile, serverID: "A", itemID: "track", provider: provider)
        precondition(owner.verifiedProvider == provider)
        precondition(PlaybackOwner(profileID: profile, serverID: "B", itemID: "track", provider: provider).verifiedProvider == nil)
        precondition(PlaybackOwner(profileID: "B", serverID: "A", itemID: "track", provider: provider).verifiedProvider == nil)
        precondition(PlaybackOwner(profileID: profile, serverID: "A", itemID: "track", provider: nil).verifiedProvider == nil)
        var endState = PlaybackEndState.ended
        precondition(endState.needsRewind)
        endState.seek(to: 30_000, duration: 100_000, asynchronous: true)
        precondition(endState == .seekingFromEnd && !endState.needsRewind)
        endState = .ended
        endState.seek(to: 0, duration: 100_000, asynchronous: true)
        precondition(!endState.needsRewind)
        endState = .ended
        endState.seek(to: 30_000, duration: 100_000, asynchronous: false)
        precondition(endState == .active && !endState.needsRewind)
        var reports: [(PlaybackOwner, Int64, String)] = []
        let reporter = PlaybackReporter(owner: owner) { source, position, _, state in
            await Task.yield()
            reports.append((source, position, state))
        }
        precondition(reporter.pending == nil)
        reporter.report(10, 100, "started")
        reporter.report(10, 100, "playing")
        reporter.report(15, 100, "paused")
        reporter.report(15, 100, "started") // AVPlayer resumes or fallback opens
        reporter.report(20, 100, "playing")
        reporter.report(5, 100, "stopped")
        await reporter.finish()
        precondition(reports.allSatisfy { $0.0 == owner })
        precondition(reports.map { $0.1 } == [10, 10, 15, 20, 5])
        precondition(reports.map { $0.2 } == ["started", "playing", "paused", "playing", "stopped"])
        let live = PlaybackReporter(owner: PlaybackOwner(profileID: "A", serverID: "A", itemID: "live", provider: nil)) {
            _, _, _, _ in fatalError("Ownerless playback cannot report progress")
        }
        live.report(0, 0, "started")
        precondition(live.pending == nil)
        let nextSession = PlaybackReporter(owner: owner) { _, _, _, state in reports.append((owner, 0, state)) }
        nextSession.report(0, 0, "started")
        await nextSession.finish()
        precondition(reports.count == 6 && reports.last?.2 == "started")
        nextSession.report(2, 0, "paused")
        nextSession.report(2, 0, "playing")
        nextSession.report(3, 0, "stopped")
        precondition(!nextSession.hasStarted)
        nextSession.report(0, 100, "started") // repeat-one reuses the same reporter
        nextSession.report(1, 100, "started")
        nextSession.report(100, 100, "stopped")
        await nextSession.finish()
        precondition(reports.dropFirst(5).map { $0.2 } == ["started", "stopped", "started", "stopped"])

        var release: CheckedContinuation<Void, Never>?
        var written: [Int64] = []
        let first = PlaybackReporter(owner: owner) { _, position, _, _ in
            if position == 30 { await withCheckedContinuation { release = $0 } }
            written.append(position)
        }
        first.report(30, 100, "playing")
        try await waitForWriter("resume ordering progress writer") { release != nil }
        let loading = PlaybackReporter.beginResumeRead()
        first.report(35, 100, "stopped")
        func position(_ read: PlaybackReporter.ResumeRead, account: String = "fixture", item: String = "track") -> Int64 {
            var session = offline!.1
            session.progressOwner = ProgressOwner(profileId: "A", serverId: "A", account: account)
            session.resumePositionMs = 30
            read.apply(to: &session, profile: "A", server: "A", item: item)
            return session.resumePositionMs
        }
        precondition(position(loading) == 35 && position(PlaybackReporter.beginResumeRead()) == 35)
        precondition(position(loading, account: "other") == 30 && position(loading, item: "other") == 30)
        let watched = PlaybackReporter.enqueueWatchedChange {
            written.append(0)
            PlaybackReporter.watchedChanged(provider: provider, item: "track")
            return true
        }
        let reopened = PlaybackReporter(owner: owner) { _, position, _, _ in written.append(position) }
        reopened.report(60, 100, "playing")
        first.report(36, 100, "stopped")
        await Task.yield()
        precondition(written.isEmpty)
        release?.resume()
        await reopened.finish()
        await first.finish()
        let updated = await watched.value
        precondition(updated && written == [30, 35, 0, 60])
        precondition(position(loading) == 60 && position(PlaybackReporter.beginResumeRead()) == 30)
        PlaybackReporter.watchedChanged(provider: provider, item: "track")
        precondition(position(loading) == 0)
        reopened.report(100, 100, "stopped")
        precondition(position(PlaybackReporter.beginResumeRead()) == 0)
        await reopened.finish()

        let stagingEngine = FeedFixtureEngine(noHandle: .init())
        let staged = PlaybackReporter(owner: owner, engine: stagingEngine)
        let beforeFailure = PlaybackReporter.beginResumeRead()
        staged.report(40, 100, "playing")
        let duringFailure = PlaybackReporter.beginResumeRead()
        precondition(position(duringFailure) == 40)
        await staged.finish()
        precondition(position(beforeFailure) == 30 && position(duringFailure) == 30)
        stagingEngine.delayDelivery = true
        staged.report(40, 100, "playing")
        staged.report(50, 100, "paused")
        for _ in 0..<200 {
            if await stagingEngine.responses.waitingDelivery != nil { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        let held = await stagingEngine.responses.waitingDelivery != nil
        precondition(held && position(beforeFailure) == 50 && position(PlaybackReporter.beginResumeRead()) == 50)
        staged.report(40, 100, "stopped")
        try await waitForWriter("failed stage behind a pending delivery") { position(beforeFailure) == 50 }
        precondition(position(PlaybackReporter.beginResumeRead()) == 50)
        await stagingEngine.responses.finishDelivery()
        await staged.finish()
        precondition(position(beforeFailure) == 50 && position(PlaybackReporter.beginResumeRead()) == 30)

        // The newer speculative report is visible when the manual ACK arrives.
        // Its failed stage must reveal zero, not the previous 50 or provider 30.
        staged.report(40, 100, "playing")
        let overlapping = PlaybackReporter.beginResumeRead()
        PlaybackReporter.watchedChanged(provider: provider, item: "track")
        precondition(position(beforeFailure) == 40 && position(overlapping) == 40)
        await staged.finish()
        precondition(position(beforeFailure) == 0 && position(overlapping) == 0)
        precondition(position(overlapping, account: "other") == 30)

        func chapter(_ title: String, _ start: Int64, _ end: Int64) -> Chapter {
            Chapter(id: title, title: title, startMs: start, endMs: end, thumbUrl: nil)
        }
        let intro = chapter("Intro", 0, 30_000)
        let recap = MediaMarker(kind: .recap, startMs: 0, endMs: 60_000)
        let opening = MediaMarker(kind: .intro, startMs: 30_000, endMs: 45_000)
        var dismissed = Set<MediaMarker>()
        func active(_ position: Int64) -> MediaMarker? {
            SkipMarkers.active(at: position, markers: [recap, opening], settings: settings, dismissed: &dismissed)
        }
        precondition(active(35_000) == recap)
        dismissed.insert(recap)
        precondition(active(35_000) == opening)
        dismissed.insert(opening)
        precondition(active(36_000) == nil && active(45_000) == nil)
        precondition(active(35_000) == opening && active(60_000) == nil && active(35_000) == recap)
        let late = MediaMarker(kind: .intro, startMs: 120_000, endMs: 130_000)
        let valid = MediaMarker(kind: .intro, startMs: 100, endMs: 10_000)
        precondition(SkipMarkers.resolve(chapters: [intro], markers: [late], durationMs: 120_000,
            isEpisode: false).first?.startMs == 0)
        precondition(SkipMarkers.resolve(chapters: [intro], markers: [valid], durationMs: 120_000,
            isEpisode: false) == [valid])
        precondition(SkipMarkers.resolve(chapters: [], markers: [late], durationMs: 0, isEpisode: false) == [late])
        for title in ["Ending", "Ending the War", "Credits", "End Credits"] {
            let detected = SkipMarkers.resolve(chapters: [chapter(title, 95_000, 120_000)], markers: [],
                durationMs: 120_000, isEpisode: false)
            precondition((detected.first?.kind == .credits) == title.hasSuffix("Credits"))
        }
        precondition(SkipMarkers.resolve(chapters: [chapter("Credits", 117_000, 140_000)], markers: [],
            durationMs: 120_000, isEpisode: false).isEmpty)
        precondition(SkipMarkers.resolve(chapters: [chapter("Intro", 0, 200_000)], markers: [],
            durationMs: 120_000, isEpisode: false) == [MediaMarker(kind: .intro, startMs: 0, endMs: 120_000)])
        var runtime = MarkerRuntime()
        let finalChapter = [chapter("Credits", 100_000, 0)]
        precondition(SkipMarkers.resolve(chapters: finalChapter, markers: [], durationMs: runtime.resolved, isEpisode: false).isEmpty)
        precondition(!runtime.needsResolution(0) && runtime.needsResolution(120_000))
        runtime.didResolve(120_000)
        let credits = MediaMarker(kind: .credits, startMs: 100_000, endMs: 120_000)
        precondition(SkipMarkers.resolve(chapters: finalChapter, embedded: [], markers: [],
            durationMs: runtime.resolved, isEpisode: false) == [credits])
        precondition(SkipMarkers.resolve(chapters: finalChapter, embedded: [intro, chapter("Credits", 110_000, 0)],
            markers: [], durationMs: runtime.resolved, isEpisode: false) ==
            [MediaMarker(kind: .intro, startMs: 0, endMs: 30_000), credits])
        precondition(!runtime.needsResolution(120_001))
        runtime.beginItem()
        precondition(!runtime.needsResolution(120_000) && !runtime.needsResolution(120_001))
        runtime.beginItem()
        precondition(runtime.needsResolution(110_000))
        let badEnd = [chapter("Scene", 0, 600_000), chapter("Credits", 100_000, 120_000),
                      chapter("Credits", 150_000, 180_000)]
        precondition(SkipMarkers.resolve(chapters: badEnd, markers: [], durationMs: 120_000,
            isEpisode: false) == [MediaMarker(kind: .credits, startMs: 100_000, endMs: 120_000)])
        precondition(SkipMarkers.resolve(chapters: badEnd, markers: [], durationMs: 0, isEpisode: false).isEmpty)
        let chapters = [chapter("Opening the case", 0, 90_000), chapter("Intro", .min, .max),
                        chapter("Credits", .max, 1), chapter("OP 1", 90_000, 150_000),
                        chapter("Credits", .max - 50_000, .max)]
        let markers = SkipMarkers.resolve(chapters: chapters, markers: [], durationMs: 0, isEpisode: true)
        precondition(markers.map(\.kind) == [.intro, .credits] && markers.first?.startMs == 90_000)
        let generic = [chapter("Chapter 1", 0, 60_000), chapter("Chapter 2", 60_000, 1_000_000)]
        precondition(SkipMarkers.resolve(chapters: generic, markers: [], durationMs: 0, isEpisode: true)
            .map(\.kind) == [.openingChapter])
    }
}

/// No Rust handle or provider connection. Only the calls used by these state
/// transitions are implemented, and the fixture controls completion order.
private final class FeedFixtureEngine: CinlumEngine, @unchecked Sendable {
    actor Responses {
        var waitingLineup: CheckedContinuation<LiveTvLineup, Never>?
        var secondLineup: LiveTvLineup?
        func setSecondLineup(_ result: LiveTvLineup?) { secondLineup = result }
        var waitingSecond: CheckedContinuation<Void, Never>?
        var holdSecond = false
        func delaySecond() { holdSecond = true }
        func finishSecond() {
            holdSecond = false
            waitingSecond?.resume()
            waitingSecond = nil
        }
        var waitingLyrics: CheckedContinuation<[LyricsLine], Error>?
        func lyrics() async throws -> [LyricsLine] {
            try await withCheckedThrowingContinuation { waitingLyrics = $0 }
        }
        func finishLyrics(_ lines: [LyricsLine]?) {
            if let lines { waitingLyrics?.resume(returning: lines) }
            else { waitingLyrics?.resume(throwing: CinlumError.Network(message: "Lyrics unavailable")) }
            waitingLyrics = nil
        }

        var waitingTrack: CheckedContinuation<Void, Never>?
        func prepareTrack() async { await withCheckedContinuation { waitingTrack = $0 } }
        func finishTrack() {
            waitingTrack?.resume()
            waitingTrack = nil
        }
        var waitingAlbum: CheckedContinuation<MediaDetail, Never>?
        func album() async -> MediaDetail { await withCheckedContinuation { waitingAlbum = $0 } }
        func finishAlbum(_ album: MediaDetail) {
            waitingAlbum?.resume(returning: album)
            waitingAlbum = nil
        }
        var waitingDelivery: CheckedContinuation<Void, Never>?
        func deliver() async { await withCheckedContinuation { waitingDelivery = $0 } }
        func finishDelivery() {
            waitingDelivery?.resume()
            waitingDelivery = nil
        }
        var waitingHome: CheckedContinuation<Void, Never>?
        var tuned: LiveTvChannel?
        var homeCalls = 0
        var attempted = [String]()
        var failSubstitute = false
        var searches = 0

        func beginFailedFallback() {
            failSubstitute = true
            searches = 0
            attempted = []
        }

        func record(_ id: String) {
            attempted.append(id)
            precondition(!failSubstitute || attempted.count <= 2, "Repeated a failed room substitute")
        }

        func recordSearch() {
            searches += 1
            precondition(searches == 1, "Repeated room search")
        }
        var explore: ExploreResult?
        var exploreCalls = 0
        var waitingExplore: CheckedContinuation<Void, Never>?
        var holdExplore = false
        func delayExplore() { holdExplore = true }
        func loadExplore() async -> ExploreResult? {
            exploreCalls += 1
            let result = explore
            if holdExplore {
                holdExplore = false
                await withCheckedContinuation { waitingExplore = $0 }
            }
            return result
        }
        func finishExplore() {
            waitingExplore?.resume()
            waitingExplore = nil
        }
        var playback: PreparedPlayback?

        func lineup() async -> LiveTvLineup {
            if waitingLineup != nil {
                if holdSecond { await withCheckedContinuation { waitingSecond = $0 } }
                return secondLineup ?? LiveTvLineup(channels: [], failedServerIds: [], failedDvrKeys: [:], failedLineupIds: [:], failedTuners: [])
            }
            return await withCheckedContinuation { waitingLineup = $0 }
        }

        func finishLink(_ channel: LiveTvChannel) {
            waitingLineup?.resume(returning: LiveTvLineup(channels: [channel], failedServerIds: [], failedDvrKeys: [:], failedLineupIds: [:], failedTuners: []))
            waitingLineup = nil
        }

        func tune(_ channel: LiveTvChannel) { tuned = channel }

        func home() async {
            homeCalls += 1
            if homeCalls == 1 { await withCheckedContinuation { waitingHome = $0 } }
        }

        func finishHome() {
            waitingHome?.resume()
            waitingHome = nil
        }

        func setExplore(_ result: ExploreResult?) { explore = result }
        func setPlayback(_ result: PreparedPlayback?) { playback = result }
    }

    let responses = Responses()

    var savedSeerrSettings: AppSettings?
    var sentSeerrRequests = [SeerrRequestPayload]()
    override func requestOnSeerrIfCurrent(profileId: String, payload: SeerrRequestPayload,
                                          expected: AppSettings) async throws {
        precondition(profileId == "A")
        guard savedSeerrSettings?.sameSeerrConfiguration(as: expected) == true else {
            throw CinlumError.InvalidInput(message: "Seerr configuration changed")
        }
        sentSeerrRequests.append(payload)
    }

    var listenerChanges = [UInt16?]()
    var rejectSettings = false
    override func configureCompanionRemote(enabled: Bool, port: UInt16) throws -> String? {
        listenerChanges.append(enabled ? port : nil)
        return enabled ? "fixture" : nil
    }
    override func drainRemoteCommands() -> [String] { [] }
    override func saveSettings(settings: AppSettings) throws {
        if rejectSettings { throw CinlumError.Storage(message: "Save failed") }
    }
    var profileID = "A"
    override func listProfiles() throws -> [UserProfile] {
        [try activeProfile(), UserProfile(id: "locked", name: "Locked", avatarUrl: nil,
            plexHomeUuid: nil, isPinProtected: true, isActive: false)]
    }
    override func linkedPlexAccounts() throws -> [LinkedPlexAccount] { [] }
    override func listServers() throws -> [ServerConnection] { [] }
    override func getCachedHome() throws -> [ServerHomeSnapshot] { [] }
    override func getSettings() throws -> AppSettings { throw CinlumError.NotFound(message: "Use defaults") }
    override func switchProfileAuthenticated(identifier: String, pin: String?) async throws -> UserProfile {
        if identifier == "pending" { await responses.prepareTrack() }
        if identifier == "locked", pin == nil { throw CinlumError.Auth(message: "PIN required") }
        profileID = identifier
        return try activeProfile()
    }
    override func activeProfile() throws -> UserProfile {
        UserProfile(id: profileID, name: "Fixture", avatarUrl: nil, plexHomeUuid: nil, isPinProtected: false, isActive: true)
    }
    var linkSearchFailed = false
    var linkSearchThrows = false
    var linkDiscoveryComplete = true
    var linkPageFailed = false
    var nestedShow: MediaItem?
    override func searchAllServers(query: String) async throws -> SearchResults {
        precondition(query == "42")
        if linkSearchThrows { throw CinlumError.Network(message: "Search unavailable") }
        return SearchResults(failedServers: linkSearchFailed ? ["A"] : [], movies: [], shows: [],
                             episodes: [], music: [], people: [])
    }
    override func getLibraryDiscovery() async throws -> LibraryDiscovery {
        let shows = LibrarySection(id: "shows", serverId: "A", serverName: "A", serverType: .jellyfin,
                                   title: "Series", kind: .shows, itemCount: nil, artUrl: nil)
        return LibraryDiscovery(sections: [shows], complete: linkDiscoveryComplete)
    }
    override func getCompleteLibrary(query: LibraryQuery) async throws -> LibraryPage {
        precondition(query.libraryId == "shows" && !query.folderMode && query.folderId == nil)
        if linkPageFailed { throw CinlumError.Network(message: "Page unavailable") }
        return LibraryPage(items: nestedShow.map { [$0] } ?? [], totalCount: nil)
    }
    override func parseDeepLink(rawUrl: String) throws -> DeepLinkAction {
        if rawUrl.contains("type=invalid") { throw CinlumError.InvalidInput(message: "Unsupported media type") }
        if rawUrl.hasPrefix("cinlum://open?profile=") {
            return .open(profile: String(rawUrl.dropFirst("cinlum://open?profile=".count)))
        }
        if rawUrl.hasPrefix("cinlum://play") {
            return .playByExternalId(mediaType: .show, tmdb: "42", tvdb: nil, imdb: nil,
                                     plex: nil, mode: "next", profile: nil)
        }
        return .tuneLiveChannel(channel: "1", serverId: "A", start: "live", profile: nil)
    }
    var failLineup = false
    override func getLiveTvLineup() async throws -> LiveTvLineup {
        if failLineup { throw CinlumError.Network(message: "Offline") }
        return await responses.lineup()
    }
    override func getDvrSchedule() async throws -> DvrSchedule { DvrSchedule(recordings: [], failedServerIds: []) }
    override func tunePlexChannel(channel: LiveTvChannel) async throws -> PreparedPlayback {
        await responses.tune(channel)
        if let result = await responses.playback { return result }
        throw CinlumError.NotFound(message: "Fixture stops at tuner dispatch")
    }
    var homeResult: ServerHomeSnapshot?
    override func getServerHome(serverId: String) async throws -> ServerHomeSnapshot {
        let home = homeResult
        await responses.home()
        if let home { return home }
        throw CinlumError.Network(message: "Offline fixture")
    }
    override func stagePlaybackReport(owner: ProgressOwner, itemId: String, positionMs: Int64,
                                      durationMs: Int64, state: String) throws -> PlaybackReport {
        if positionMs == 40 { throw CinlumError.Storage(message: "Write failed") }
        return PlaybackReport(noHandle: .init())
    }
    override func stageWatchedReport(owner: ProgressOwner, itemId: String, watched: Bool) throws -> PlaybackReport {
        PlaybackReport(noHandle: .init())
    }
    var deliveryError: CinlumError?
    var delayDelivery = false
    override func deliverPlaybackReport(report: PlaybackReport) async throws {
        if delayDelivery { await responses.deliver() }
        if let deliveryError { throw deliveryError }
    }
    var subtitleWrites = 0
    override func downloadOnlineSubtitle(serverId: String, itemId: String, downloadKey: String) async throws {
        subtitleWrites += 1
    }
    var queuedItems = [String]()
    override func enqueueDownloadForProfile(profileId: String, item: MediaItem, versionId: String?) async throws -> DownloadItem {
        precondition(profileId == "A" && [.track, .episode].contains(item.mediaType) && versionId == nil)
        queuedItems.append(item.id)
        if queuedItems.count == 1 { throw CinlumError.Network(message: "Queue fixture") }
        let row = DownloadItem(id: item.id, serverId: item.serverId, itemId: item.id, title: item.title,
            subtitle: nil, mediaType: item.mediaType, thumbUrl: nil, status: .queued, progress: 0, downloadedBytes: 0,
            totalBytes: 0, localPath: nil, errorMessage: nil, profileId: profileId, versionId: nil,
            durationMs: item.durationMs, progressOwner: nil)
        queuedRows.append(row)
        return row
    }
    var acceptPause = false
    override func pauseDownloadChecked(downloadId: String) throws {
        precondition(downloadId == queuedRows.first?.id)
        if !acceptPause { throw CinlumError.NotFound(message: "No active transfer") }
    }
    var rules = [SyncRule]()
    override func listSyncRules() throws -> [SyncRule] { rules }
    var queuedRows = [DownloadItem]()
    var downloadReads = 0
    override func listDownloads() throws -> [DownloadItem] {
        downloadReads += 1
        return queuedRows
    }
    override func mergeHomeHubs(hubs: [Hub]) -> [Hub] { hubs }
    override func getExploreResult() async throws -> ExploreResult {
        guard let result = await responses.loadExplore() else { throw CinlumError.Network(message: "Offline fixture") }
        return result
    }
    override func preparePlayback(serverId: String, itemId: String, versionId: String?,
                                  quality: TranscodeQuality) async throws -> PreparedPlayback {
        await responses.record(serverId)
        if itemId == "delayed-error" {
            await responses.prepareTrack()
            throw CinlumError.Network(message: "Delayed launch failure")
        }
        if await responses.failSubstitute { throw CinlumError.Network(message: "Offline copy") }
        if serverId == "B" { throw CinlumError.Network(message: "Offline room source") }
        guard let result = await responses.playback else { throw CinlumError.NotFound(message: "Missing fixture") }
        return result
    }
    override func shuffleLibraryFolder(serverId: String, libraryId: String, folderId: String) async throws -> [MediaItem] {
        precondition(serverId == "A" && libraryId == "library" && folderId == "folder")
        return []
    }
    override func shuffleLibrary(serverId: String, libraryId: String) async throws -> [MediaItem] {
        precondition(serverId == "A" && libraryId == "library")
        guard let item = await responses.playback?.detail?.item else { return [] }
        return [item]
    }
    override func lookupMediaCopies(item: MediaItem) async throws -> MediaCopySearch {
        MediaCopySearch(matches: [], complete: item.id != "partial")
    }
    override func getMediaDetail(serverId: String, itemId: String) async throws -> MediaDetail {
        if itemId == "delay" { return await responses.album() }
        guard let detail = await responses.playback?.detail else { throw CinlumError.NotFound(message: "Missing fixture") }
        return detail
    }
    var activity: (title: String, playing: Bool, remaining: Int64?)?
    override func updateDiscordPresence(title: String, subtitle: String?, isPlaying: Bool, remainingSecs: Int64?) {
        activity = (title, isPlaying, remainingSecs)
    }
    override func getInstantMix(serverId: String, itemId: String) async throws -> [MediaItem] {
        await responses.album().children
    }
    override func getTrackLyrics(serverId: String, itemId: String) async throws -> [LyricsLine] {
        if itemId == "lyrics" { return try await responses.lyrics() }
        return []
    }
    var preparedTrack: PlaybackSessionInfo?
    private let versionLock = NSLock()
    private var versions = [String?]()
    var requestedVersions: [String?] { versionLock.withLock { versions } }
    override func startPlaybackSession(serverId: String, itemId: String, versionId: String?,
                                       quality: TranscodeQuality) async throws -> PlaybackSessionInfo {
        versionLock.withLock { versions.append(versionId) }
        if itemId == "delayed-track" { await responses.prepareTrack() }
        if let preparedTrack { return preparedTrack } // getSettings stops the fixture before decoding.
        throw CinlumError.Network(message: "Stop fixture before audio decoding")
    }
    var roomRequests: UInt64 = 0
    override func wtPrepareRoom(roomCode: String?, relayUrl: String?) throws -> UInt64 {
        roomRequests += 1
        return roomRequests
    }
    var room: WatchTogetherRoomState?
    override func wtState() -> WatchTogetherRoomState? { room }
    override func wtSetOffset(offsetMs: Int64) { room?.localOffsetMs = offsetMs }
    var publications = [Int64]()
    override func wtSetMediaForEpoch(roomCode: String, relayUrl: String, selfPeerId: String, mediaEpoch: Int64,
                                     item: MediaItem, versionId: String?, positionMs: Int64) throws -> Bool {
        precondition(roomCode == room?.roomCode && relayUrl == room?.relayUrl &&
            selfPeerId == room?.selfPeerId && mediaEpoch == room?.mediaEpoch)
        publications.append(positionMs)
        if publications.count == 1 { return false }
        throw CinlumError.InvalidInput(message: "Stale publication")
    }
    var lastStatus: (player: String, match: String?)?
    var polls = 0
    override func wtDrainEvents() -> [WatchTogetherEvent] {
        polls += 1
        return []
    }
    override func wtReportStatusForEpoch(roomCode: String, relayUrl: String, selfPeerId: String,
                                         mediaEpoch: Int64, playerState: String, matchState: String?) -> Bool {
        precondition(roomCode == room?.roomCode && relayUrl == room?.relayUrl &&
            selfPeerId == room?.selfPeerId && mediaEpoch == room?.mediaEpoch && matchState != nil)
        lastStatus = (playerState, matchState)
        return true
    }
    override func searchRoomCopies(query: String, failedServer: String, failedItem: String) async throws -> SearchResults {
        await responses.recordSearch()
        precondition(failedServer == "B" && failedItem == "remote")
        guard let item = await responses.playback?.detail?.item else { throw CinlumError.Network(message: "Missing copy") }
        return SearchResults(failedServers: [], movies: [item], shows: [], episodes: [], music: [], people: [])
    }
    override func clearDiscordPresence() { activity = nil }
}

extension PlaybackFixtures {
    private static func checkIncludedWatchChanges(_ movie: MediaItem) {
        var child = movie
        child.id = "episode"
        child.mediaType = .episode
        var extra = movie
        extra.id = "extra"
        var related = movie
        related.id = "related"
        var other = child
        other.serverId = "other"
        let page = MediaDetail(item: movie, versions: [], chapters: [], markers: [], cast: [],
            directors: [], extras: [extra], related: [related], children: [child], trackerScores: [])
        let included = [child, extra, related]
        var details = DetailSources()
        let stale = details.begin()
        for item in included + [other] { details.acknowledgeWatched(true, for: item) }
        details.publish(page, request: stale)
        precondition(details.displayedItems(included).allSatisfy(\.isWatched))
        let failed = details.begin()
        details.replaceCopies(CopyLookup(failed: [movie.scopedID]), primary: movie.scopedID, request: failed)
        precondition(details.displayedItems(included).allSatisfy(\.isWatched))
        let fresh = details.begin()
        details.publish(page, request: fresh)
        precondition(details.displayedItems(included) == included && details.displayedItem(other).isWatched)

        // Only rows present in this read and acknowledged before it began expire.
        details.acknowledgeWatched(true, for: extra)
        details.acknowledgeWatched(true, for: related)
        let partial = details.begin()
        details.acknowledgeWatched(true, for: child)
        var subset = page
        subset.related = []
        details.publish(subset, request: partial)
        precondition(details.displayedItems(included).map(\.isWatched) == [true, false, true])
        details.publish(page, request: fresh)
        precondition(details.displayedItems(included).map(\.isWatched) == [true, false, true])
    }

    private static func checkWatchedResults(_ movie: MediaItem) {
        var copy = movie
        copy.serverId += "-other"
        let duplicates = [[movie, movie], [movie, copy]].lazy.flatMap { $0 }
        precondition(uniqueSearchSuggestions(from: duplicates) == [movie, copy])
        let many = (0..<30).map { index in
            var item = movie
            item.id = String(index)
            return item
        }
        precondition(uniqueSearchSuggestions(from: many) == Array(many.prefix(24)))
        var other = movie
        other.serverId = "B"
        var watched = movie
        watched.isWatched = true
        var library = [movie, other]
        var search = SearchResults(failedServers: [], movies: library, shows: [], episodes: [], music: [], people: [])
        search.people = ["René", "Ari", "Rene\u{301}", "Ari", "Renée"].enumerated().map { index, name in
            PersonCredit(id: String(index), name: name, role: nil, kind: "actor", thumbUrl: nil)
        }
        precondition(search.uniquePeople.map(\.name) == ["René", "Ari", "Renée"])
        precondition(search.uniquePeople.map(\.id) == ["0", "1", "4"])
        library.updateWatched(watched)
        search.updateWatched(watched)
        precondition(library == [watched, other] && search.movies == library)
        search.updateWatched(movie)
        precondition(search.movies == [movie, other])

        var acknowledged = DetailSources()
        let staleRead = acknowledged.begin()
        acknowledged.acknowledgeWatchChange(movie)
        _ = acknowledged.begin() // The detail refresh failed after the write succeeded.
        precondition(acknowledged.displayedItem(movie) == watched && acknowledged.displayedItem(other) == other)
        let stale = MediaDetail(item: movie, versions: [], chapters: [], markers: [], cast: [],
            directors: [], extras: [], related: [], children: [], trackerScores: [])
        acknowledged.publish(stale, request: staleRead)
        precondition(acknowledged.displayedItem(acknowledged.values[0].item) == watched)
        acknowledged.acknowledgeWatchChange(watched)
        precondition(acknowledged.displayedItem(watched) == movie)
        let freshRead = acknowledged.begin()
        acknowledged.publish(stale, request: freshRead)
        precondition(acknowledged.displayedItem(watched) == watched)

        var sources = DetailSources()
        let initial = sources.begin()
        let refresh = sources.begin()
        var detail = MediaDetail(item: watched, versions: [], chapters: [], markers: [], cast: [],
                                 directors: [], extras: [], related: [], children: [], trackerScores: [])
        sources.publish(detail, request: refresh)
        detail.item = movie
        sources.publish(detail, request: initial)
        detail.item = other
        sources.replaceCopies(CopyLookup(details: [detail]), primary: movie.scopedID, request: initial)
        precondition(sources.values.map(\.item) == [watched, other])
        let older = sources.begin()
        let failed = sources.begin()
        sources.replaceCopies(CopyLookup(failed: [other.scopedID]), primary: movie.scopedID, request: failed)
        precondition(sources.values.map(\.item) == [watched, other])
        let unavailable = sources.begin()
        sources.replaceCopies(CopyLookup(authoritative: false), primary: movie.scopedID, request: unavailable)
        precondition(sources.values.map(\.item) == [watched, other])
        let removal = sources.begin()
        sources.replaceCopies(CopyLookup(), primary: movie.scopedID, request: removal)
        sources.publish(detail, request: older)
        precondition(sources.values.map(\.item) == [watched])
        let inFlight = sources.begin()
        let stillGone = sources.begin()
        sources.replaceCopies(CopyLookup(), primary: movie.scopedID, request: stillGone)
        sources.replaceCopies(CopyLookup(details: [detail]), primary: movie.scopedID, request: inFlight)
        precondition(sources.values.map(\.item) == [watched])
        var lateFirstRead = detail
        lateFirstRead.item.serverId = "not-previously-listed"
        sources.replaceCopies(CopyLookup(details: [lateFirstRead]), primary: movie.scopedID, request: inFlight)
        precondition(sources.values.map(\.item) == [watched])
        let restored = sources.begin()
        sources.publish(detail, request: restored)
        precondition(sources.values.map(\.item) == [watched, other])
        sources = DetailSources()
        let fallback = sources.begin()
        _ = sources.begin() // action refresh fails
        sources.publish(detail, request: fallback)
        precondition(sources.values == [detail])
    }

    @MainActor
    private static func checkSubtitleRefresh(_ movie: MediaItem, stream: MediaStream, session: PlaybackSessionInfo) async throws {
        let engine = FeedFixtureEngine(noHandle: .init())
        let downloads = SubtitleDownloads()
        let key = "choice"
        func refresh(existing: [MediaStream] = []) async -> SubtitleDownloads.Refresh? {
            await downloads.fetch(key, item: movie, edition: "second", existing: existing, engine: engine) { true }
        }
        let missing = await refresh()
        precondition(missing == nil && downloads.pendingKeys == [key] && engine.subtitleWrites == 1)
        var subtitle = stream
        subtitle.id = "17"
        subtitle.kind = .subtitle
        subtitle.isExternal = true
        subtitle.externalUrl = "https://fixture.invalid/subtitle"
        var version = MediaVersion(providerIndex: nil, id: "first", partId: "1", partKey: nil, title: "",
            filePath: nil, container: nil, sizeBytes: nil, bitrate: nil, videoResolution: nil, videoCodec: nil,
            audioCodec: nil, audioChannels: nil, streams: [subtitle])
        var detail = MediaDetail(item: movie, versions: [version], chapters: [], markers: [], cast: [],
                                 directors: [], extras: [], related: [], children: [], trackerScores: [])
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        let wrongEdition = await refresh()
        precondition(wrongEdition == nil && downloads.pendingKeys == [key])
        version.id = "second"
        subtitle.id = "42"
        version.streams = [stream, subtitle]
        detail.versions.append(version)
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        var current = true
        let stale = await downloads.fetch(key, item: movie, edition: "second", existing: [], engine: engine) {
            defer { current = false }
            return current
        }
        precondition(stale == nil)
        // A single new subtitle may come from another client. Show it but
        // keep the original download key available for read-only refreshes.
        let tracks = await refresh()
        precondition(tracks?.streams == [subtitle] && tracks?.hasNewTracks == true)
        precondition(downloads.pendingKeys == [key] && engine.subtitleWrites == 1)
        let repeated = await refresh(existing: [subtitle])
        precondition(repeated?.streams == [subtitle] && repeated?.hasNewTracks == false && engine.subtitleWrites == 1)

        var old = subtitle
        old.isSelected.toggle()
        old.externalUrl = "https://fixture.invalid/alternate"
        var late = subtitle
        late.id = "43"
        let removed = await refresh(existing: [old, late])
        precondition(removed?.streams == [subtitle] && removed?.hasNewTracks == false)
        precondition(downloads.pendingKeys == [key] && engine.subtitleWrites == 1)
        detail.versions[1].streams = [stream]
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        let empty = await refresh(existing: [subtitle])
        precondition(empty?.streams == [] && empty?.hasNewTracks == false && engine.subtitleWrites == 1)
        version.streams.append(late)
        detail.versions[1] = version
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        let ambiguous = await downloads.fetch("second", item: movie, edition: "second", existing: [old], engine: engine) { true }
        precondition(ambiguous?.streams == [subtitle, late] && downloads.message != nil)
        precondition(downloads.pendingKeys == [key, "second"] && engine.subtitleWrites == 2)
        for outstanding in [key, "second"] {
            let retry = await downloads.fetch(outstanding, item: movie, edition: "second",
                existing: [subtitle, late], engine: engine) { true }
            precondition(retry?.hasNewTracks == false && engine.subtitleWrites == 2)
        }
        var later = subtitle
        later.id = "44"
        detail.versions[1].streams.append(later)
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        let updated = await downloads.fetch("second", item: movie, edition: "second",
            existing: [subtitle, late], engine: engine) { true }
        precondition(updated?.streams == [subtitle, late, later] && downloads.pendingKeys == [key, "second"])
        precondition(engine.subtitleWrites == 2)
        let single = SubtitleDownloads()
        let several = await single.fetch("third", item: movie, edition: "second", existing: [old], engine: engine) { true }
        precondition(several?.streams == updated?.streams && single.pendingKeys == ["third"] && single.message != nil)
        var extra = subtitle
        extra.id = "45"
        detail.versions[1].streams.append(extra)
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        let next = await single.fetch("third", item: movie, edition: "second",
            existing: [subtitle, late, later], engine: engine) { true }
        precondition(next?.streams == [subtitle, late, later, extra] && single.pendingKeys == ["third"])
        precondition(single.message != nil && engine.subtitleWrites == 3)

        let url = URL(string: "https://fixture.invalid/video/:/transcode/universal/start.m3u8?mediaIndex=2&session=old&directStream=1")!
        let direct = URL(string: "https://fixture.invalid/movie.mp4")!
        var route = AVPlaybackRoute(preferred: direct, hls: url)
        let local = AVPlaybackRoute(preferred: direct)
        var pipSession = session
        pipSession.isOffline = false
        pipSession.audioStreams = [stream]
        pipSession.subtitleStreams = [subtitle] // external sidecar
        func preferPiP(_ target: AVPlaybackRoute, conversion: Bool) -> Bool {
            target.prefersPictureInPicture(enabled: true, audioOnly: false, shader: "none",
                                           needsConversion: conversion, session: pipSession)
        }
        precondition(preferPiP(local, conversion: false))
        precondition(!preferPiP(local, conversion: true))
        precondition(preferPiP(route, conversion: true))
        precondition(!route.prefersPictureInPicture(enabled: false, audioOnly: false, shader: "none",
                                                   needsConversion: false, session: pipSession))
        precondition(!route.prefersPictureInPicture(enabled: true, audioOnly: true, shader: "none",
                                                   needsConversion: false, session: pipSession))
        precondition(!route.prefersPictureInPicture(enabled: true, audioOnly: false, shader: "anime",
                                                   needsConversion: false, session: pipSession))
        pipSession.subtitleStreams[0].isExternal = false
        precondition(!preferPiP(route, conversion: true))
        precondition(preferPiP(route, conversion: false))
        pipSession.subtitleStreams = []
        var alternate = stream
        alternate.id = "alternate"
        pipSession.audioStreams.append(alternate)
        precondition(!preferPiP(route, conversion: true))
        let other = AVPlaybackRoute(hls: URL(string: "https://fixture.invalid/other.m3u8"))
        precondition(preferPiP(other, conversion: true))
        var edition = session
        edition.versionId = "second"
        edition.isOffline = false
        edition.subtitleStreams = [subtitle]
        var pref = ScopedTrackPref(itemKey: "A::movie::second", audioStreamId: nil,
            subtitleStreamId: AVSubtitleChoice.plex(subtitle.id).persistedID(selected: "av-option:other"),
            audioDelayMs: 0, subtitleDelayMs: 0)
        precondition(pref.plexSubtitleID == subtitle.id && pref.subtitleStreamId != subtitle.id)
        func restoredChoice() -> AVSubtitleChoice {
            AVSubtitleChoice.restore(pref, session: edition, route: route)
        }
        precondition(restoredChoice() == .plex(subtitle.id))
        precondition(AVSubtitleChoice.restore(pref, session: edition, route: AVPlaybackRoute(preferred: direct)) == .automatic)
        edition.versionId = "first"
        precondition(restoredChoice() == .automatic)
        edition.versionId = "second"
        edition.subtitleStreams = [late]
        precondition(restoredChoice() == .automatic)
        edition.subtitleStreams = [subtitle]
        edition.subtitleStreams[0].isExternal = false
        precondition(restoredChoice() == .plex(subtitle.id))
        let pip = PlexHLS(url, restarting: true)!
        let converted = pip.pictureInPictureURL(audioID: "17", subtitleID: "23")!
        let fields = URLComponents(url: converted, resolvingAgainstBaseURL: false)!.queryItems!
        precondition(fields.contains(URLQueryItem(name: "audioStreamID", value: "17")))
        precondition(fields.contains(URLQueryItem(name: "subtitleStreamID", value: "23")))
        precondition(fields.contains(URLQueryItem(name: "subtitles", value: "burn")))
        precondition(pip.pictureInPictureURL(audioID: nil, subtitleID: "23&path=other") == nil)
        let off = pip.pictureInPictureURL(audioID: nil, subtitleID: nil)!
        precondition(off.absoluteString.contains("subtitleStreamID=0") && !off.absoluteString.contains("subtitles=burn"))
        edition.subtitleStreams = [subtitle]
        precondition(route.reloadURL(burning: nil) == direct && route.hasFallback)
        precondition(route.takeFallback() == url && !route.hasFallback)
        let reload = route.reloadURL(burning: restoredChoice().plexID)!
        // A failed replacement must not become the next launch's route, even
        // if a delay or audio preference is saved during preparation.
        pref.subtitleStreamId = "av-option:other"
        var choice = AVSubtitleChoice.pendingPlex(subtitle.id)
        pref.subtitleStreamId = choice.persistedID(selected: nil, previous: pref.subtitleStreamId)
        precondition(!choice.retryWithoutPlex(saved: pref))
        precondition(choice == .off && !choice.confirmReload())
        precondition(restoredChoice() == .native("av-option:other"))
        choice = .pendingPlex(subtitle.id)
        precondition(choice.confirmReload() && !choice.confirmReload())
        pref.audioStreamId = "av-option:commentary"
        var replacement = pref
        replacement.audioStreamId = "fallback"
        replacement.subtitleStreamId = choice.persistedID(selected: nil)
        pref = replacement.preservingAudio(from: pref)
        precondition(pref.audioStreamId == "av-option:commentary")
        choice = restoredChoice()
        precondition(choice == .plex(subtitle.id))
        precondition(choice.retryWithoutPlex(saved: pref))
        replacement.audioStreamId = nil
        replacement.subtitleStreamId = choice.persistedID(selected: nil)
        pref = replacement.preservingAudio(from: pref)
        precondition(restoredChoice() == .off && pref.audioStreamId == "av-option:commentary")
        replacement.itemKey = "A::movie::first"
        precondition(replacement.preservingAudio(from: pref).audioStreamId == nil)
        choice = .off
        precondition(!choice.confirmReload() && choice.persistedID(selected: "other") == nil)
        pref.subtitleStreamId = AVSubtitleChoice.off.persistedID(selected: "av-option:other")
        precondition(pref.subtitleStreamId == nil && restoredChoice() == .off)
        precondition(route.reloadURL(burning: restoredChoice().plexID) == url && route.takeFallback() == nil)
        for id in ["av-option:other", subtitle.id] {
            pref.subtitleStreamId = AVSubtitleChoice.native(id).persistedID(selected: nil)
            precondition(pref.plexSubtitleID == nil && restoredChoice().nativeID == id)
        }
        let restored = PlexHLS(route.reloadURL(burning: nil)!, restarting: true)!.playlist
        let restoredFields = URLComponents(url: restored, resolvingAgainstBaseURL: false)!.queryItems!
        precondition(restoredFields.contains(URLQueryItem(name: "mediaIndex", value: "2")))
        precondition(!restoredFields.contains { ["subtitles", "subtitleStreamID"].contains($0.name) })
        let query = URLComponents(url: reload, resolvingAgainstBaseURL: false)!.queryItems!
        for (name, value) in [("subtitleStreamID", "42"), ("mediaIndex", "2"), ("directStream", "0"), ("subtitles", "burn")] {
            precondition(query.contains(URLQueryItem(name: name, value: value)))
        }
    }

    @MainActor
    private static func checkDetailActions(_ movie: MediaItem, session: PlaybackSessionInfo) async throws {
        let engine = FeedFixtureEngine(noHandle: .init())
        let state = AppState(engine: engine, settings: AppState.defaultSettings())
        state.activeProfile = try engine.activeProfile()
        var playback = session
        playback.resumePositionMs = 42_000
        await engine.responses.setPlayback(PreparedPlayback(detail: nil, session: playback))
        await state.launchPlayback(serverId: movie.serverId, itemId: movie.id, item: movie, fromBeginning: true)
        precondition(state.activeVideoSession?.resumePositionMs == 0)
        await state.launchPlayback(serverId: movie.serverId, itemId: movie.id, item: movie)
        precondition(state.activeVideoSession?.resumePositionMs == 42_000)

        var season = movie
        season.mediaType = .season
        season.viewOffsetMs = 0
        season.isWatched = false
        season.viewedLeafCount = 0
        precondition(season.canMarkWatched && !season.canMarkUnwatched && !season.canDownload)
        season.viewedLeafCount = 1
        precondition(season.canMarkUnwatched)
        var first = movie
        first.mediaType = .episode
        first.parentId = season.id
        first.id = "episode-1"
        var second = first
        second.id = "episode-2"
        var other = first
        other.serverId = "another-server"
        var foreign = second
        foreign.parentId = "another-season"
        let items = [movie, other, first, foreign, second, first]
        precondition(season.seasonEpisodes(in: items) == [first, second])
        precondition(movie.seasonEpisodes(in: items).isEmpty)
        let owner = ProgressOwner(profileId: "A", serverId: movie.serverId, account: "fixture")
        await state.enqueueSeason(season, episodes: items, action: .init(revision: UUID(), owner: owner))
        precondition(engine.queuedItems.isEmpty)
        await state.enqueueSeason(season, episodes: items, action: .init(revision: state.profileRevision, owner: owner))
        precondition(engine.queuedItems == [first.id, second.id])
        precondition(state.errorBanner?.contains("1 of 2 episodes") == true && state.downloads.map(\.itemId) == [second.id])
    }

    @MainActor
    private static func checkPublication(room: WatchTogetherRoomState, movie: MediaItem, session: PlaybackSessionInfo) async throws {
        let engine = FeedFixtureEngine(noHandle: .init())
        engine.room = room
        engine.room?.isHost = true
        let state = AppState(engine: engine, settings: AppState.defaultSettings())
        state.activeProfile = try engine.activeProfile()
        let detail = MediaDetail(item: movie, versions: [], chapters: [], markers: [], cast: [],
                                 directors: [], extras: [], related: [], children: [], trackerScores: [])
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        state.settings.discordRpcEnabled = true
        await state.playMedia(movie)
        guard let activity = state.videoReporter?.activity else { fatalError("Missing video activity callback") }
        precondition(engine.activity == nil)
        activity(.playing, 10_000, 100_000)
        precondition(engine.activity?.title == movie.title && engine.activity?.remaining == 90)
        activity(.paused, 25_000, 100_000)
        precondition(engine.activity?.playing == false && engine.activity?.remaining == nil)
        activity(.playing, 45_000, 100_000)
        precondition(engine.activity?.playing == true && engine.activity?.remaining == 55)
        activity(.stopped, 100_000, 100_000)
        precondition(engine.activity == nil)
        activity(.playing, 0, 0)
        precondition(engine.activity?.playing == true && engine.activity?.remaining == nil)
        state.settings.discordRpcEnabled = false
        activity(.playing, 10_000, 100_000)
        precondition(engine.activity == nil)
        state.settings.discordRpcEnabled = true
        activity(.playing, 20_000, 100_000)
        state.updateRoomPlayer(.ready, duration: 100_000, position: 10_000, video: state.videoID)
        state.sampleRoomPosition(60_000, video: state.videoID)
        state.sampleRoomPosition(99_000, video: UUID())
        state.startWatchTogetherPolling()
        for _ in 0..<200 {
            if engine.polls >= 2 { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        state.stopWatchTogetherPolling()
        precondition(engine.polls >= 2 && engine.publications == [10_000, 60_000])
        let previous = state.videoID
        var episode = detail
        episode.item.id = "episode"
        episode.item.mediaType = .episode
        episode.item.serverType = .plex
        episode.item.grandparentTitle = nil
        episode.item.subtitle = "Season 1"
        // Use a readable local file. The fixture installs the session without decoding.
        let local = URL(fileURLWithPath: #filePath)
        let download = DownloadItem(id: "offline-episode", serverId: episode.item.serverId, itemId: episode.item.id,
            title: episode.item.title, subtitle: episode.item.subtitle, mediaType: .episode, thumbUrl: nil,
            status: .completed, progress: 1, downloadedBytes: 100, totalBytes: 100, localPath: local.path,
            errorMessage: nil, profileId: "A", versionId: "local", durationMs: 100_000, progressOwner: nil)
        engine.queuedRows = [download]
        let originalRoom = engine.room
        await state.launchPlayback(serverId: download.serverId, itemId: download.itemId, downloadID: download.id)
        precondition(state.videoID != previous && state.activeVideoItem?.id == download.itemId)
        precondition(state.activeVideoSession?.isOffline == true && state.activeVideoSession?.streamUrl == local.absoluteString)
        precondition(state.roomSharingWarning?.contains("series title") == true && state.errorBanner == nil)
        state.updateRoomPlayer(.ready, duration: 100_000, position: 0, video: state.videoID)
        precondition(engine.publications.count == 2 && engine.room == originalRoom && state.transport(in: engine.room) == .local)
        episode.item.serverType = .jellyfin
        episode.item.subtitle = "Example Series"
        await engine.responses.setPlayback(PreparedPlayback(detail: episode, session: session))
        let offlineVideoID = state.videoID
        await state.playMedia(episode.item)
        precondition(state.videoID != offlineVideoID && state.activeVideoItem?.grandparentTitle == "Example Series")
        precondition(state.roomSharingWarning == nil)
        activity(.paused, 25_000, 100_000)
        precondition(engine.activity == nil)
        state.videoReporter?.activity?(.playing, 0, 100_000)
        activity(.stopped, 25_000, 100_000)
        precondition(engine.activity?.remaining == 100)
        state.servers = [ServerConnection(id: "A", name: "A", serverType: .plex, baseUrl: "",
            alternateUrls: [], accessToken: "", userId: nil, machineId: "fixture", isOwned: true, isOnline: true, profileId: "A")]
        let channel = LiveTvChannel(id: "local-channel", serverId: "A", serverName: "A", number: "1", callSign: "ABC",
            name: "News", thumbUrl: nil, isFavorite: false, currentProgram: nil, dvrKey: 17, lineupId: "live")
        var live = detail
        live.item.id = channel.id
        live.item.title = channel.name
        live.item.mediaType = .channel
        live.item.serverType = .plex
        await engine.responses.setPlayback(PreparedPlayback(detail: live, session: session))
        await state.tune(channel)
        state.updateRoomPlayer(.ready, duration: 100_000, position: 0, video: state.videoID)
        precondition(state.activeVideoItem == live.item && engine.publications.count == 2)
        precondition(engine.room?.currentTitle == room.currentTitle)
    }

    @MainActor
    private static func checkDeferredRoomOffset(room: WatchTogetherRoomState, movie: MediaItem,
                                                session: PlaybackSessionInfo) async throws {
        let engine = FeedFixtureEngine(noHandle: .init())
        engine.room = room
        let state = AppState(engine: engine, settings: AppState.defaultSettings())
        state.activeProfile = try engine.activeProfile()
        await engine.responses.setPlayback(PreparedPlayback(detail: nil, session: session))
        await state.playMedia(movie)
        let video = state.videoID
        var updates = [RoomUpdate]()
        let observer = state.roomUpdates.sink { updates.append($0) }
        defer {
            observer.cancel()
            state.stopWatchTogetherPolling()
        }
        func nextPoll() async throws -> RoomUpdate {
            let count = updates.count
            for _ in 0..<200 {
                try await Task.sleep(for: .milliseconds(10))
                if updates.count > count { return updates[count] }
            }
            fatalError("Missing room poll")
        }

        // The player is opening. Neither a skipped event nor an old window
        // acknowledging it should consume the correction.
        state.adjustRoomOffset(500, in: room)
        precondition(updates.count == 1 && updates[0].offsetChanged)
        state.didApplyRoomOffset(updates[0], video: UUID())
        engine.room?.positionMs = 30_000
        state.startWatchTogetherPolling()
        let buffering = try await nextPoll()
        precondition(buffering.offsetChanged)
        state.setRemoteForeground(false)
        state.updateRoomPlayer(.ready, duration: 100_000, position: 30_000, video: video)
        engine.room?.positionMs = 31_000
        state.setRemoteForeground(true)
        let ready = try await nextPoll()
        precondition(ready.seekTarget(position: 31_000, duration: 100_000) == 31_500)
        state.didApplyRoomOffset(ready, video: video)
        let normal = try await nextPoll()
        precondition(normal.seekTarget(position: 31_000, duration: 100_000) == nil)
        precondition(normal.seekTarget(position: 20_000, duration: 100_000) == 31_500)

        state.adjustRoomOffset(nil, in: room)
        precondition(updates.last?.offsetChanged == true)
        engine.room?.mediaEpoch += 1
        let changedRoom = try await nextPoll()
        precondition(!changedRoom.offsetChanged)
        state.adjustRoomOffset(500, in: changedRoom.room)
        precondition(updates.last?.offsetChanged == true)
        await state.playMedia(movie)
        let replacement = try await nextPoll()
        precondition(state.videoID != video && !replacement.offsetChanged)
    }

    @MainActor
    private static func checkRoomFallback(room: WatchTogetherRoomState, movie: MediaItem, session: PlaybackSessionInfo) async throws {
        let engine = FeedFixtureEngine(noHandle: .init())
        engine.room = room
        let state = AppState(engine: engine, settings: AppState.defaultSettings())
        state.activeProfile = try engine.activeProfile()
        state.servers = ["A","B"].map {
            ServerConnection(id: $0, name: $0, serverType: .plex, baseUrl: "", alternateUrls: [], accessToken: "",
                             userId: nil, machineId: $0, isOwned: true, isOnline: $0 == "A", profileId: "A")
        }
        let detail = MediaDetail(item: movie, versions: [], chapters: [], markers: [], cast: [],
                                 directors: [], extras: [], related: [], children: [], trackerScores: [])
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        var untitled = room
        untitled.currentTitle = nil
        untitled.currentExternalIds = nil
        untitled.cinlumServerId = movie.serverId
        untitled.cinlumItemId = movie.id
        untitled.cinlumVersionId = session.versionId
        precondition(untitled.hasRoomMedia && untitled.mediaDisplayTitle == "Untitled media")
        let direct = FeedFixtureEngine(noHandle: .init())
        direct.room = untitled
        let local = AppState(engine: direct, settings: AppState.defaultSettings())
        local.activeProfile = state.activeProfile
        local.servers = state.servers
        await direct.responses.setPlayback(PreparedPlayback(detail: detail, session: session))
        await local.openRoomMedia(untitled)
        let directAttempts = await direct.responses.attempted
        precondition(directAttempts == [movie.serverId] && local.activeVideoItem == movie && local.errorBanner == nil)
        untitled.cinlumItemId = nil
        untitled.currentTitle = " "
        precondition(!untitled.hasRoomMedia)
        untitled.currentTitle = "Example"
        precondition(untitled.hasRoomMedia && untitled.mediaDisplayTitle == "Example")

        let pending = state.reservePlayback(in: nil)!
        var stale = room
        stale.mediaEpoch += 1
        await state.openRoomMedia(stale)
        precondition(state.isCurrent(pending))
        await state.openRoomMedia(room, scene: UUID())
        precondition(state.isCurrent(pending))
        let cancelled = Task { @MainActor in
            withUnsafeCurrentTask { $0?.cancel() }
            await state.openRoomMedia(room)
        }
        await cancelled.value
        precondition(state.isCurrent(pending))
        await state.openRoomMedia(room)
        precondition(!state.isCurrent(pending))
        let attempted = await engine.responses.attempted
        precondition(attempted == ["B", "A"] && state.activeVideoItem == movie && state.errorBanner == nil)
        state.updateRoomPlayer(.ready, duration: 100_000, position: 0, video: state.videoID)
        var corrections = [Int64]()
        engine.room?.positionMs = 30_000
        let observer = state.roomUpdates.sink { update in
            let position = corrections.last ?? 30_000
            if let target = update.seekTarget(position: position, duration: 100_000) { corrections.append(target) }
        }
        state.adjustRoomOffset(500, in: room)
        let poll = RoomUpdate(room: engine.room!)
        precondition(poll.seekTarget(position: 30_000, duration: 100_000) == nil)
        precondition(poll.seekTarget(position: 20_000, duration: 100_000) == 30_500)
        state.adjustRoomOffset(nil, in: room)
        observer.cancel()
        precondition(corrections == [30_500, 30_000])
        state.setRemoteForeground(false)
        precondition(engine.lastStatus?.player == "idle" && engine.lastStatus?.match == "matched")
        state.setRemoteForeground(true)
        precondition(engine.lastStatus?.player == "ready")
        state.closeVideoPlayer()
        precondition(engine.lastStatus?.player == "idle" && engine.lastStatus?.match == "matched")

        await engine.responses.beginFailedFallback()
        engine.lastStatus = nil
        await state.openRoomMedia(room)
        state.startWatchTogetherPolling()
        for _ in 0..<200 {
            if engine.polls >= 2 { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        state.stopWatchTogetherPolling()
        let failures = await engine.responses.attempted
        let searches = await engine.responses.searches
        precondition(engine.polls >= 2 && failures == ["B", "A"] && searches == 1)
        precondition(state.activeVideoItem == nil && state.errorBanner?.contains("Offline copy") == true)
        precondition(engine.lastStatus?.player == "idle" && engine.lastStatus?.match == "unavailable")
    }

    @MainActor
    private static func checkFeeds(channel: LiveTvChannel, track: MediaItem, offline: PlaybackSessionInfo) async throws {
        let engine = FeedFixtureEngine(noHandle: .init())
        let state = AppState(engine: engine, settings: AppState.defaultSettings())
        state.activeProfile = try engine.activeProfile()
        state.servers = [ServerConnection(id: "A", name: "A", serverType: .plex, baseUrl: "",
            alternateUrls: [], accessToken: "", userId: nil, machineId: "fixture", isOwned: true, isOnline: true, profileId: "A")]

        func wait(_ condition: () async -> Bool) async throws {
            for _ in 0..<200 {
                if await condition() { return }
                try await Task.sleep(for: .milliseconds(10))
            }
            fatalError("Timed out waiting for fixture")
        }

        let homeEngine = FeedFixtureEngine(noHandle: .init())
        let home = AppState(engine: homeEngine, settings: AppState.defaultSettings())
        home.activeProfile = try homeEngine.activeProfile()
        home.servers = state.servers
        var item = track
        item.serverId = "A"
        item.isWatched = false
        var other = item
        other.serverId = "B"
        let hubs = ["home.continue", "discover"].map {
            Hub(id: $0, title: $0, hubKey: $0, serverId: nil, items: [item, other])
        }
        home.discoverHubs = hubs
        homeEngine.homeResult = ServerHomeSnapshot(server: state.servers[0], libraries: [], hubs: hubs, error: nil)
        let staleHome = Task { await home.refreshAll() }
        try await wait { await homeEngine.responses.waitingHome != nil }
        let watchAction = AppState.MediaAction(revision: home.profileRevision,
            owner: ProgressOwner(profileId: "A", serverId: "A", account: "test"))
        homeEngine.deliveryError = .Network(message: "Rejected")
        let rejected = await home.toggleWatched(item, action: watchAction).value
        precondition(!rejected && home.errorBanner == "Rejected" && home.discoverHubs == hubs)
        homeEngine.deliveryError = .WatchedChangeAccepted(message: "Cleanup failed")
        let accepted = await home.toggleWatched(item, action: watchAction).value
        func acknowledged() -> Bool {
            home.discoverHubs.count == 2 && home.discoverHubs.allSatisfy { $0.items.map(\.isWatched) == [true, false] }
        }
        precondition(accepted && home.errorBanner == "Cleanup failed" && acknowledged())
        await homeEngine.responses.finishHome()
        await staleHome.value
        precondition(acknowledged())
        homeEngine.homeResult?.error = "Cached rows"
        await home.refreshAll(afterWrite: true)
        precondition(acknowledged())
        let successful = homeEngine.homeResult
        homeEngine.homeResult = nil
        await home.refreshAll()
        precondition(acknowledged())
        homeEngine.homeResult = successful
        homeEngine.homeResult?.error = nil
        await home.refreshAll()
        precondition(home.discoverHubs == hubs)
        homeEngine.deliveryError = nil
        let changed = await home.toggleWatched(item, action: watchAction).value
        precondition(changed && acknowledged())

        let remoteEngine = FeedFixtureEngine(noHandle: .init())
        let preferences = AppState(engine: remoteEngine, settings: AppState.defaultSettings())
        preferences.activeProfile = try remoteEngine.activeProfile()
        remoteEngine.rejectSettings = true
        preferences.settings.companionRemoteEnabled = true
        preferences.saveSettings()
        precondition(!preferences.settings.companionRemoteEnabled && remoteEngine.listenerChanges.isEmpty)
        remoteEngine.rejectSettings = false
        preferences.settings.companionRemoteEnabled = true
        preferences.saveSettings()
        let port = preferences.settings.companionRemotePort
        precondition(remoteEngine.listenerChanges == [port] && preferences.pairingCode == "fixture")
        remoteEngine.rejectSettings = true
        preferences.settings.playbackDefaults.speed = 2
        preferences.saveSettings()
        precondition(preferences.pairingCode == "fixture" && preferences.settings.companionRemoteEnabled)
        preferences.settings.companionRemoteEnabled = false
        preferences.settings.companionRemotePort = port &+ 1
        preferences.saveSettings()
        precondition(remoteEngine.listenerChanges == [port] && preferences.pairingCode == "fixture")
        precondition(preferences.settings.companionRemoteEnabled && preferences.settings.companionRemotePort == port)
        preferences.setRemoteForeground(false)

        for target in ["latest", "closed", "locked"] {
            let links = FeedFixtureEngine(noHandle: .init())
            let destination = AppState(engine: links, settings: AppState.defaultSettings())
            destination.activeProfile = try links.activeProfile()
            let scene = UUID()
            destination.connectScene(scene)
            destination.handleDeepLink(URL(string: "cinlum://open?profile=pending")!, scene: scene)
            try await wait { await links.responses.waitingTrack != nil }
            destination.handleDeepLink(URL(string: "cinlum://open?profile=superseded")!, scene: scene)
            await Task.yield()
            destination.handleDeepLink(URL(string: "cinlum://open?profile=\(target)")!, scene: scene)
            await Task.yield()
            if target == "closed" { destination.disconnectScene(scene) }
            await links.responses.finishTrack()
            await destination.linkTask?.value
            precondition(destination.errorBanner == nil)
            precondition(destination.activeProfile?.id == (target == "latest" ? target : "pending"))
            precondition(destination.pendingLinkProfile?.id == (target == "locked" ? target : nil))
            precondition(destination.showProfileSwitcher == (target == "locked"))
        }
        state.handleDeepLink(URL(string: "cinlum://play?type=invalid&tmdb=42")!)
        precondition(state.errorBanner == "Unsupported media type")
        state.errorBanner = nil

        let authEngine = FeedFixtureEngine(noHandle: .init())
        let owner = AppState(engine: authEngine, settings: AppState.defaultSettings())
        owner.activeProfile = try authEngine.activeProfile()
        let revision = owner.profileRevision
        let host = try owner.prepareRoomConnection(code: nil, relay: nil)!
        let duplicate = try owner.prepareRoomConnection(code: "ABC123", relay: nil)
        precondition(owner.isConnectingRoom && duplicate == nil && authEngine.roomRequests == 1)
        var auth = ServerAuthSession()
        let poll = Task { try? await Task.sleep(for: .seconds(30)); return () }
        auth.task = poll
        auth.quickConnect = QuickConnectState(secret: "fixture", code: "123456", authenticated: false)
        let observation = owner.$profileRevision.dropFirst().sink { _ in auth.cancel() }
        try await owner.switchProfile(identifier: "B", pin: nil)
        observation.cancel()
        precondition(owner.profileRevision != revision && auth.quickConnect == nil && poll.isCancelled)
        precondition(!owner.didConnectServer(revision: revision) && !owner.isConnectingRoom)
        let join = try owner.prepareRoomConnection(code: "ABC123", relay: nil)!
        owner.finishRoomConnection(host)
        precondition(owner.isConnectingRoom)
        owner.finishRoomConnection(join)
        precondition(!owner.isConnectingRoom && authEngine.roomRequests == 2)

        for scenario in ["search", "searchThrows", "discovery", "page", "empty", "nested"] {
            let links = FeedFixtureEngine(noHandle: .init())
            let player = AppState(engine: links, settings: AppState.defaultSettings())
            player.activeProfile = try links.activeProfile()
            links.linkSearchFailed = scenario == "search"
            links.linkSearchThrows = scenario == "searchThrows" || scenario == "nested"
            links.linkDiscoveryComplete = scenario != "discovery" && scenario != "nested"
            links.linkPageFailed = scenario == "page"
            if scenario == "nested" {
                var show = track
                show.mediaType = .show
                show.serverId = "A"
                show.externalIds.tmdb = "42"
                links.nestedShow = show
            }
            player.handleDeepLink(URL(string: "cinlum://play?type=show&tmdb=42")!)
            if scenario == "nested" {
                try await wait { await links.responses.attempted == ["A"] }
            } else {
                try await wait { player.errorBanner != nil }
                let message = ["discovery", "page"].contains(scenario) ? "incomplete" : "No matching title"
                precondition(player.errorBanner?.contains(message) == true)
            }
        }

        for scenario in ["closed", "changed", "cancelled", "current"] {
            let scene = UUID()
            state.connectScene(scene)
            let launch = Task { await state.launchPlayback(serverId: "A", itemId: "delayed-error", scene: scene) }
            try await wait { await engine.responses.waitingTrack != nil }
            if scenario == "closed" { state.disconnectScene(scene) }
            if scenario == "changed" { state.activeProfile?.id = "B" }
            if scenario == "cancelled" { launch.cancel() }
            await engine.responses.finishTrack()
            await launch.value
            precondition((state.errorBanner != nil) == (scenario == "current"))
            state.errorBanner = nil
            state.activeProfile = try engine.activeProfile()
            state.disconnectScene(scene)
        }

        let visible = AppState(engine: engine, settings: AppState.defaultSettings())
        await engine.responses.delaySecond()
        let firstRefresh = Task { await visible.refreshLiveTV() }
        try await wait { await engine.responses.waitingLineup != nil }
        let closed = Task { await visible.refreshLiveTV() }
        try await wait { await engine.responses.waitingSecond != nil }
        closed.cancel()
        await engine.responses.finishSecond()
        _ = await closed.value
        precondition(visible.waitingForLineup)
        await engine.responses.finishLink(channel)
        _ = await firstRefresh.value
        precondition(visible.liveChannels == [channel] && visible.dvr.loaded)
        precondition(!visible.waitingForLineup && !visible.refreshingLiveTV)

        for byTuner in [true, false] {
            var old = channel
            old.dvrKey = 17
            old.lineupId = "shared"
            var fresh = old
            fresh.dvrKey = 18
            if !byTuner { fresh.serverId = "B" }
            let partial = LiveTvLineup(channels: [fresh], failedServerIds: ["A"],
                failedDvrKeys: byTuner ? ["A": [17]] : [:], failedLineupIds: byTuner ? ["A": ["shared"]] : [:],
                failedTuners: byTuner ? [LiveTvTuner(serverId: "A", lineupId: "shared", dvrKey: 17)] : [])
            let feeds = AppState(engine: engine, settings: AppState.defaultSettings())
            await engine.responses.setSecondLineup(partial)
            let earlier = Task { await feeds.refreshLiveTV() }
            try await wait { await engine.responses.waitingLineup != nil }
            await feeds.refreshLiveTV()
            precondition(feeds.liveChannels == [fresh] && feeds.incompleteLineup)
            await engine.responses.finishLink(old)
            let merged = await earlier.value
            precondition(feeds.liveChannels == [old, fresh] && feeds.incompleteLineup && merged == feeds.liveChannels)
            await engine.responses.setSecondLineup(nil)
        }

        let liveEngine = FeedFixtureEngine(noHandle: .init())
        let channels = AppState(engine: liveEngine, settings: AppState.defaultSettings())
        channels.activeProfile = try liveEngine.activeProfile()
        liveEngine.failLineup = true
        await channels.openLiveChannel("absent", server: "A", scene: nil)
        precondition(channels.errorBanner?.contains("Retry") == true)
        liveEngine.failLineup = false
        await liveEngine.responses.setSecondLineup(LiveTvLineup(channels: [], failedServerIds: ["B"],
            failedDvrKeys: [:], failedLineupIds: [:], failedTuners: []))
        let pendingChannels = Task { await channels.refreshLiveTV() }
        try await wait { await liveEngine.responses.waitingLineup != nil }
        for server: String? in ["A", "B", nil] {
            channels.errorBanner = nil
            await channels.openLiveChannel("absent", server: server, scene: nil)
            precondition(channels.errorBanner?.contains(server == "A" ? "unavailable" : "Retry") == true)
        }
        await liveEngine.responses.finishLink(channel)
        _ = await pendingChannels.value

        precondition(state.waitingForLineup)
        state.handleDeepLink(URL(string: "cinlum://live?channel=1&server=A")!)
        try await wait { await engine.responses.waitingLineup != nil }
        precondition(state.waitingForLineup && state.refreshingLiveTV)
        await state.refreshLiveTV() // the view publishes a newer, empty response
        precondition(!state.waitingForLineup && !state.incompleteLineup)
        await engine.responses.finishLink(channel)
        try await wait { state.errorBanner != nil }
        precondition(state.liveChannels.isEmpty && state.errorBanner?.contains("unavailable") == true)
        state.errorBanner = nil

        for number in ["1", "missing"] {
            let scene = UUID()
            state.connectScene(scene)
            let link = Task { await state.openLiveChannel(number, server: "A", scene: scene) }
            try await wait { await engine.responses.waitingLineup != nil }
            state.disconnectScene(scene)
            await engine.responses.finishLink(channel)
            await link.value
            let tuned = await engine.responses.tuned
            precondition(tuned == nil && state.errorBanner == nil)
        }

        var replacement = channel
        replacement.dvrKey = 99
        await engine.responses.setSecondLineup(LiveTvLineup(channels: [channel, replacement], failedServerIds: [],
            failedDvrKeys: [:], failedLineupIds: [:], failedTuners: []))
        let link = Task { await state.openLiveChannel("1", server: "A", scene: nil) }
        try await wait { await engine.responses.waitingLineup != nil }
        await state.refreshLiveTV()
        await engine.responses.finishLink(channel)
        await link.value
        let tuned = await engine.responses.tuned
        precondition(tuned == replacement && state.liveChannels == [channel, replacement])
        state.errorBanner = nil

        let refresh = Task { await state.refreshAll() }
        try await wait { await engine.responses.waitingHome != nil }
        await state.refreshAll()
        let reads = engine.downloadReads
        state.refreshDownloads()
        precondition(engine.downloadReads == reads + 1 && state.isLoadingDiscover)
        await state.refreshAll(afterWrite: true)
        await state.refreshAll(afterWrite: true)
        await engine.responses.finishHome()
        await refresh.value
        let calls = await engine.responses.homeCalls
        precondition(calls == 2 && !state.isLoadingDiscover)

        await engine.responses.setExplore(ExploreResult(rows: [], configured: true, failedRowIds: []))
        await engine.responses.delayExplore()
        let visibleWindow = Task { await state.refreshExplore() }
        try await wait { await engine.responses.waitingExplore != nil }
        var started = false
        let closingWindow = Task { @MainActor in
            started = true
            await state.refreshExplore()
        }
        try await wait { started }
        closingWindow.cancel()
        await engine.responses.finishExplore()
        await closingWindow.value
        await visibleWindow.value
        let callsToExplore = await engine.responses.exploreCalls
        precondition(callsToExplore == 1 && state.exploreResult?.configured == true && !state.isLoadingExplore)

        await engine.responses.delayExplore()
        let stale = Task { await state.refreshExplore() }
        try await wait { await engine.responses.waitingExplore != nil }
        state.settings.seerrAddress = "https://other.invalid"
        state.saveSettings()
        await engine.responses.setExplore(nil)
        await state.refreshExplore()
        await engine.responses.finishExplore()
        await stale.value
        precondition(state.exploreResult == nil && state.exploreFailed && !state.isLoadingExplore)

        for configured in [false, true] {
            await engine.responses.setExplore(ExploreResult(rows: [], configured: configured, failedRowIds: []))
            await state.refreshExplore()
            precondition(state.exploreResult?.configured == configured && !state.exploreFailed)
        }
        await engine.responses.setExplore(ExploreResult(rows: [], configured: true, failedRowIds: ["seerr"]))
        await state.refreshExplore()
        precondition(state.exploreFailed)
        await engine.responses.setExplore(nil)
        await state.refreshExplore()
        precondition(state.exploreFailed && state.exploreResult == nil)

        let search = state.seerrRevision
        state.settings.playbackDefaults.speed = 2
        precondition(search == state.seerrRevision)
        state.settings.seerrAddress = "http://fixture.invalid"
        precondition(search != state.seerrRevision && state.seerrNeedsSave)
        let changedURL = state.seerrRevision
        state.settings.allowsSeerrHTTP = true
        precondition(changedURL != state.seerrRevision)
        let changedConsent = state.seerrRevision
        state.settings.seerrApiKey = "fixture"
        precondition(changedConsent != state.seerrRevision)
        state.saveSettings()
        precondition(!state.seerrNeedsSave && search != state.seerrRevision)
        let target = SeerrTarget(profile: state.activeProfile!.id, settings: state.settings,
                                 type: .movie, tmdb: 42)
        let request = ConfirmedSeerrRequest(target: target, settings: state.settings, is4k: true, seasons: [])
        for change in ["address", "key", "consent"] {
            var changed = state.settings
            switch change {
            case "address": changed.seerrAddress = "https://other.invalid"
            case "key": changed.seerrApiKey = "replacement-fixture"
            default: changed.allowsSeerrHTTP = false
            }
            engine.savedSeerrSettings = changed
            do {
                try await request.send(using: engine)
                fatalError("Seerr submission ignored changed \(change)")
            } catch CinlumError.InvalidInput { }
        }
        precondition(engine.sentSeerrRequests.isEmpty)
        engine.savedSeerrSettings = state.settings
        try await request.send(using: engine)
        precondition(engine.sentSeerrRequests == [SeerrRequestPayload(tmdbId: 42, mediaType: .movie,
            is4k: true, seasons: [], serverId: nil, profileId: nil, rootFolder: nil)])
        precondition(state.beginSeerrRequest(target))
        var shared = state.settings
        shared.seerrAddress = " " + target.reservation.address + "// "
        let secondProfile = SeerrTarget(profile: "B", settings: shared, type: .movie, tmdb: 42)
        precondition(target != secondProfile && !state.beginSeerrRequest(secondProfile))
        shared.seerrAddress = "HTTP://FIXTURE.invalid:80/"
        precondition(!state.beginSeerrRequest(SeerrTarget(profile: "B", settings: shared, type: .movie, tmdb: 42)))
        precondition(!shared.allowsSeerrHTTP && !shared.sameSeerrConfiguration(as: state.settings))
        var secure = shared
        secure.seerrAddress = "https://SEERR.example:443/Case/"
        let secureTarget = SeerrTarget(profile: "A", settings: secure, type: .movie, tmdb: 42)
        precondition(state.beginSeerrRequest(secureTarget))
        secure.seerrAddress = "https://seerr.example/Case"
        precondition(!state.beginSeerrRequest(SeerrTarget(profile: "B", settings: secure, type: .movie, tmdb: 42)))
        for address in ["https://seerr.example/case", "https://seerr.example:9443/Case"] {
            secure.seerrAddress = address
            let distinct = SeerrTarget(profile: "B", settings: secure, type: .movie, tmdb: 42)
            precondition(state.beginSeerrRequest(distinct))
            state.finishSeerrRequest(distinct)
        }
        state.finishSeerrRequest(secureTarget)
        var proxy = shared
        proxy.seerrAddress = target.reservation.address + "/proxy/"
        var otherKey = shared
        otherKey.seerrApiKey = "other-fixture"
        for different in [SeerrTarget(profile: "B", settings: proxy, type: .movie, tmdb: 42),
                          SeerrTarget(profile: "B", settings: otherKey, type: .movie, tmdb: 42),
                          SeerrTarget(profile: "B", settings: shared, type: .show, tmdb: 42),
                          SeerrTarget(profile: "B", settings: shared, type: .movie, tmdb: 43)] {
            precondition(state.beginSeerrRequest(different))
            state.finishSeerrRequest(different)
        }
        state.finishSeerrRequest(target)
        precondition(state.beginSeerrRequest(secondProfile))
        state.finishSeerrRequest(secondProfile)

        var schedule = RecordingSchedule()
        let rows = ["A", "B"].map {
            DvrRecording(id: "1", serverId: $0, title: "News", channelName: "Local", startEpoch: 0,
                         endEpoch: 100, status: "scheduled", isSeriesRule: false)
        }
        schedule.apply(DvrSchedule(recordings: rows, failedServerIds: []))
        schedule.apply(DvrSchedule(recordings: [], failedServerIds: ["B"]))
        precondition(schedule.failed && schedule.recordings == [rows[1]] && schedule.staleServers == ["B"])
        schedule.apply(nil)
        precondition(schedule.failed && schedule.recordings == [rows[1]])
        schedule.apply(DvrSchedule(recordings: [], failedServerIds: []))
        precondition(schedule.loaded && !schedule.failed && schedule.recordings.isEmpty)
        let failedB = DvrSchedule(recordings: [], failedServerIds: ["B"])
        schedule.apply(failedB)
        schedule.apply(DvrSchedule(recordings: rows, failedServerIds: []), newer: [LiveTVCoverage(nil, failedB)])
        precondition(schedule.failed && schedule.recordings == [rows[1]] && schedule.staleServers == ["B"])
        schedule.apply(nil)
        schedule.apply(DvrSchedule(recordings: rows, failedServerIds: []), newer: [LiveTVCoverage(nil, nil)])
        precondition(schedule.failed && schedule.recordings == rows && schedule.staleServers == ["A", "B"])

        state.activeVideoSession = offline
        await state.launchPlayback(serverId: "A", itemId: track.id)
        precondition(state.activeVideoSession == offline && state.musicPlayer.currentTrack == nil)
        let detail = MediaDetail(item: track, versions: [], chapters: [], markers: [], cast: [],
                                 directors: [], extras: [], related: [], children: [], trackerScores: [])
        await engine.responses.setPlayback(PreparedPlayback(detail: detail, session: offline))
        let library = LibrarySection(id: "library", serverId: "A", serverName: "Local", serverType: .plex,
                                     title: "Music", kind: .music, itemCount: nil, artUrl: nil)
        let shuffle = LibraryShuffle()
        for destination: String? in [nil, "B::library", library.scopedID] {
            shuffle.show(library.scopedID)
            let intent = state.reservePlayback(in: nil)!
            var accepted = false
            let pending = Task {
                await engine.responses.prepareTrack()
                accepted = shuffle.accepts(library.scopedID) && state.isCurrent(intent)
            }
            shuffle.task = pending
            try await wait { await engine.responses.waitingTrack != nil }
            shuffle.show(destination)
            await engine.responses.finishTrack()
            await pending.value
            precondition(accepted == (destination == library.scopedID))
            precondition(pending.isCancelled == (destination != library.scopedID))
        }
        let rootItem = try await library.shuffledItem(in: nil, engine: engine)
        let emptyFolderItem = try await library.shuffledItem(in: "folder", engine: engine)
        precondition(rootItem == track && emptyFolderItem == nil, "An empty folder must not fall back to root shuffle")
        await state.launchPlayback(serverId: "A", itemId: track.id)
        precondition(state.activeVideoSession == nil && state.musicPlayer.currentTrack == track)

        // A collection request in another scene must release the current video.
        let first = UUID(), second = UUID()
        state.connectScene(first)
        state.connectScene(second)
        let remote = MusicPlayerEngine()
        var retries = 0
        remote.willPlay = { retries += 1 }
        remote.playbackError = "Failed"
        remote.receiveRemote("play")
        precondition(retries == 0)
        remote.queue = [track]
        remote.durationMs = 30_000
        remote.receiveRemote("seek_forward")
        precondition(remote.currentTimeMs == 0)
        remote.receiveRemote("play")
        precondition(retries == 1)
        remote.stop()
        state.musicPlayer.configure(engine: engine)
        state.musicPlayer.profileID = state.activeProfile?.id
        var video = detail
        video.item.mediaType = .movie
        await engine.responses.setPlayback(PreparedPlayback(detail: video, session: offline))
        await state.playMedia(video.item, scene: first)
        precondition(state.playbackScenes.owns(first) && state.activeVideoSession != nil)
        var album = detail
        album.item.mediaType = .album
        await engine.responses.setPlayback(PreparedPlayback(detail: album, session: offline))
        await state.playMedia(album.item, scene: second)
        precondition(state.playbackScenes.owns(first) && state.activeVideoSession != nil)
        album.children = [track]
        for scenario in ["newer", "disconnected", "cancelled", "stopped", "connected"] {
            let mix = state.startInstantMix(for: album.item, scene: second)!
            try await wait { await engine.responses.waitingAlbum != nil }
            switch scenario {
            case "newer": _ = state.reservePlayback(in: first)
            case "disconnected": state.disconnectScene(second)
            case "cancelled": mix.cancel()
            case "stopped": state.musicPlayer.stop()
            default: break
            }
            await engine.responses.finishAlbum(album)
            await mix.value
            if scenario == "connected" {
                precondition(state.activeVideoSession == nil && state.musicPlayer.currentTrack == track)
                await engine.responses.setPlayback(PreparedPlayback(detail: video, session: offline))
                await state.playMedia(video.item, scene: first)
            } else {
                precondition(state.playbackScenes.owns(first) && state.activeVideoSession != nil)
            }
            state.connectScene(second)
        }
        var delayed = album.item
        delayed.id = "delay"
        var artist = track
        artist.mediaType = .artist
        for disconnect in [true, false] {
            let request = Task { await state.playMedia(artist, scene: second, collectionChildren: [delayed]) }
            try await wait { await engine.responses.waitingAlbum != nil }
            if disconnect { state.disconnectScene(second) }
            let shuffle = disconnect ? nil : state.reservePlayback(in: first)
            await engine.responses.finishAlbum(album)
            await request.value
            precondition(state.playbackScenes.owns(first) && state.activeVideoSession != nil)
            if let shuffle {
                precondition(state.isCurrent(shuffle))
                let newer = state.reservePlayback(in: second)!
                precondition(!state.isCurrent(shuffle) && state.isCurrent(newer))
                let stale = AppState.PlaybackIntent(id: newer.id, scene: second, revision: UUID())
                precondition(!state.isCurrent(stale))
            }
            state.connectScene(second)
        }
        // An unavailable child list is retryable. A successful empty list
        // has already been tested above and cannot displace the playing video.
        state.errorBanner = nil
        await engine.responses.setPlayback(nil)
        await state.playMedia(album.item, scene: second)
        precondition(state.errorBanner != nil && state.playbackScenes.owns(first))
        state.errorBanner = nil
        await engine.responses.setPlayback(PreparedPlayback(detail: album, session: offline))
        await state.playMedia(album.item, scene: second)
        precondition(state.playbackScenes.owner == nil && state.activeVideoSession == nil)
        precondition(state.musicPlayer.currentTrack == track)
        var next = track
        next.id = "track-two"
        album.children = [track, artist, next]
        await engine.responses.setPlayback(PreparedPlayback(detail: album, session: offline))
        let action = AppState.MediaAction(revision: state.profileRevision,
            owner: ProgressOwner(profileId: "A", serverId: track.serverId, account: "fixture"))
        await state.enqueue(album.item, action: action, versionID: "album-edition")
        precondition(engine.queuedItems == [track.id, next.id] && state.errorBanner?.contains("1 of 2") == true)
        precondition(state.downloads.map(\.itemId) == [next.id] && state.downloads[0].canPause)
        state.settings.seerrAddress = "https://draft.invalid/unsaved"
        state.errorBanner = nil
        state.pauseDownload(state.downloads[0])
        precondition(state.errorBanner == "No active transfer" && state.downloads[0].canPause)
        engine.acceptPause = true
        state.errorBanner = nil
        state.pauseDownload(state.downloads[0])
        precondition(state.errorBanner == nil && state.downloads[0].canPause)
        engine.queuedRows[0].status = .paused
        state.refreshDownloads()
        precondition(state.downloads[0].canResume && !state.downloads[0].canPause)
        engine.rules = [SyncRule(id: "rule", serverId: "A", itemId: next.id, title: "Test", keepUnwatchedCount: 1,
                                 includeSpecials: false, profileId: "A", enabled: true)]
        state.refreshSyncRules()
        precondition(state.syncRules == engine.rules)
        engine.rules = []
        state.refreshSyncRules()
        precondition(state.syncRules.isEmpty && state.seerrNeedsSave && state.settings.seerrAddress == "https://draft.invalid/unsaved")
        engine.queuedRows[0].status = .completed
        state.refreshDownloads()
        precondition(state.downloads[0].status == .completed && !state.downloads[0].canPause)
        var lyricTrack = track
        lyricTrack.id = "lyrics"
        let music = state.musicPlayer
        await state.playMedia(lyricTrack, scene: second)
        try await wait { await engine.responses.waitingLyrics != nil }
        precondition(music.lyrics == .loading)
        await engine.responses.finishLyrics(nil)
        try await wait { music.lyrics == .failed }
        music.seek(toMs: 5_000)
        music.loadLyrics()
        try await wait { await engine.responses.waitingLyrics != nil }
        precondition(music.lyrics == .loading && music.currentTimeMs == 5_000)
        await engine.responses.finishLyrics([])
        try await wait { music.lyrics == .loaded([]) }
        precondition(music.currentTrack == lyricTrack && music.currentTimeMs == 5_000)
        let lines = [LyricsLine(timestampMs: 1_000, text: "Fixture line")]
        await state.playMedia(lyricTrack, scene: second)
        try await wait { await engine.responses.waitingLyrics != nil }
        await engine.responses.finishLyrics(lines)
        try await wait { music.lyrics == .loaded(lines) }
        await state.playMedia(lyricTrack, scene: second)
        try await wait { await engine.responses.waitingLyrics != nil }
        guard let staleLyrics = music.lyricsTask else { fatalError("Missing pending lyrics task") }
        await state.playMedia(track, scene: second)
        try await wait { music.lyrics == .loaded([]) }
        await engine.responses.finishLyrics(lines)
        await staleLyrics.value
        precondition(music.lyrics == .loaded([]))
        music.stop()
        precondition(music.lyrics == .idle)

        var delayedTrack = track
        delayedTrack.id = "delayed-track"
        engine.preparedTrack = offline
        engine.preparedTrack?.resumePositionMs = 15_000
        await state.playMedia(track, versionId: "picked", scene: second)
        precondition(music.currentTimeMs == 15_000 && engine.requestedVersions.last == "picked")
        music.addToQueue(track) // Same media ID, different row.
        music.moveInQueue(from: [0], to: 2)
        var loads = engine.requestedVersions.count
        func waitForLoad() async throws {
            loads += 1
            try await wait { engine.requestedVersions.count == loads && music.playbackError != nil }
        }
        music.selectQueueEntry(1)
        try await waitForLoad()
        precondition(music.currentTimeMs == 0 && engine.requestedVersions.last == "picked")
        music.retry()
        try await waitForLoad()
        precondition(music.currentTimeMs == 15_000 && engine.requestedVersions.last == "picked")
        music.selectQueueEntry(0)
        try await waitForLoad()
        precondition(music.currentTimeMs == 15_000 && engine.requestedVersions.last! == nil)
        music.removeFromQueue(at: [0])
        try await waitForLoad()
        precondition(engine.requestedVersions.last == "picked")

        let initialLoad = Task { await state.playMedia(delayedTrack, versionId: "second", scene: second) }
        try await wait { await engine.responses.waitingTrack != nil }
        await engine.responses.finishTrack()
        await initialLoad.value
        loads = engine.requestedVersions.count
        music.selectQueueEntry(0)
        try await wait { await engine.responses.waitingTrack != nil }
        music.seek(toMs: 1_000)
        await engine.responses.finishTrack()
        try await waitForLoad()
        precondition(music.currentTimeMs == 1_000 && engine.requestedVersions.last == "second")
        // Fail once before a session is available, then again in getSettings
        // after choosing an offset. Both must retain a scrub across retries.
        let prepared = engine.preparedTrack
        engine.preparedTrack = nil
        music.retry()
        try await wait { await engine.responses.waitingTrack != nil }
        await engine.responses.finishTrack()
        try await waitForLoad()
        precondition(music.currentTimeMs == 1_000)
        engine.preparedTrack = prepared
        for position: Int64 in [1_000, 0, 27_000] {
            if position != 1_000 { music.seek(toMs: position) }
            music.retry()
            try await wait { await engine.responses.waitingTrack != nil }
            await engine.responses.finishTrack()
            try await waitForLoad()
            precondition(music.currentTimeMs == position && engine.requestedVersions.last == "second")
        }
        music.addToQueue(delayedTrack)
        music.selectQueueEntry(1)
        try await wait { await engine.responses.waitingTrack != nil }
        await engine.responses.finishTrack()
        try await waitForLoad()
        precondition(music.currentTimeMs == 15_000 && engine.requestedVersions.last! == nil)

        for position: Int64 in [1_000, 0, 27_000] {
            let preparing = Task { await state.playMedia(delayedTrack, scene: second) }
            try await wait { await engine.responses.waitingTrack != nil }
            state.musicPlayer.seek(toMs: 8_000)
            state.musicPlayer.seek(toMs: position)
            await engine.responses.finishTrack()
            await preparing.value
            precondition(state.musicPlayer.currentTimeMs == position)
        }
        for stop in [true, false] {
            let preparing = Task { await state.playMedia(delayedTrack, scene: second) }
            try await wait { await engine.responses.waitingTrack != nil }
            state.musicPlayer.seek(toMs: 20_000)
            if stop { state.musicPlayer.stop() }
            await state.playMedia(track, scene: second)
            await engine.responses.finishTrack()
            await preparing.value
            precondition(state.musicPlayer.currentTrack == track && state.musicPlayer.currentTimeMs == 15_000)
        }
        engine.preparedTrack = nil
        let start = Task { await state.playMedia(delayedTrack, scene: second) }
        try await wait { await engine.responses.waitingTrack != nil }
        state.disconnectScene(second)
        await engine.responses.finishTrack()
        await start.value
        precondition(!state.musicPlayer.isPlaying && state.musicPlayer.playbackError == nil)
        // The queue is now independent of the closed window.
        state.musicPlayer.retry()
        try await wait { await engine.responses.waitingTrack != nil }
        state.disconnectScene(first)
        await engine.responses.finishTrack()
        try await wait { state.musicPlayer.playbackError != nil }
    }
}
