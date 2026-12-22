import Combine
import Foundation

@main
struct HomeLoadingCheck {
    @MainActor
    private static func waitFor(_ description: String, _ ready: () -> Bool) async throws {
        for _ in 0..<150 {
            if ready() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        fatalError("Timed out waiting for \(description)")
    }

    @MainActor
    private static func checkStagedReports(_ state: AppState, movie: MediaItem) async throws {
        let engine = state.engine
        let server = try engine.listServers().first { $0.id == "test-server" }!
        let provider = engine.mediaActionOwner(server: server)
        let owner = PlaybackOwner(profileID: provider.profileId, serverID: provider.serverId,
                                  itemID: "queued", provider: provider)
        var release: CheckedContinuation<Void, Never>?
        let busy = PlaybackReporter(owner: owner) { _, _, _, _ in
            await withCheckedContinuation { release = $0 }
        }
        busy.report(100, 1000, "playing")
        try await waitFor("blocked delivery") { release != nil }
        let reporter = PlaybackReporter(owner: owner, engine: engine)
        reporter.report(200, 1000, "paused")
        reporter.report(300, 1000, "stopped")
        try await waitFor("durable stop before delivery") {
            engine.downloadResumePosition(owner: provider, itemId: owner.itemID) == 300
        }
        var marked = movie
        marked.id = owner.itemID
        marked.isWatched = false
        let change = state.toggleWatched(marked, action: state.mediaAction(for: marked)!)
        let otherOwner = PlaybackOwner(profileID: provider.profileId, serverID: provider.serverId,
                                       itemID: "other", provider: provider)
        let other = PlaybackReporter(owner: otherOwner, engine: engine)
        other.report(400, 1000, "stopped")
        try await waitFor("unrelated stop while a watched change awaits delivery") {
            engine.downloadResumePosition(owner: provider, itemId: otherOwner.itemID) == 400
        }
        let replay = PlaybackReporter(owner: owner, engine: engine)
        replay.report(50, 1000, "playing")
        try await waitFor("durable new session before delivery") {
            engine.downloadResumePosition(owner: provider, itemId: owner.itemID) == 50
        }
        release?.resume()
        await replay.finish()
        let changed = await change.value
        precondition(changed)
        precondition(engine.downloadResumePosition(owner: provider, itemId: otherOwner.itemID) == 0)
        precondition(engine.downloadResumePosition(owner: provider, itemId: owner.itemID) == 0)
    }

    @MainActor
    private static func checkRemote(_ state: AppState, port: UInt16, directory: String) async throws {
        guard let code = state.pairingCode, var track = state.activeVideoItem,
              var session = state.activeVideoSession else { fatalError("Missing video fixture") }
        let client = URLSession(configuration: .ephemeral)
        let socket = client.webSocketTask(with: URL(string: "ws://127.0.0.1:\(port)")!)
        socket.resume()
        defer { client.invalidateAndCancel() }
        _ = try await socket.receive()
        try await socket.send(.string(#"{"pair":"\#(code)"}"#))
        var video = [String]()
        let observer = state.videoCommands.sink { video.append($0) }
        defer { observer.cancel() }
        try await socket.send(.string(#"{"command":"seek_forward"}"#))
        try await waitFor("paired video dispatch") { video == ["seek_forward"] }
        let owner = state.videoID
        var retired = [UUID]()
        let retirement = state.retiringVideo.sink { retired.append($0) }
        defer { retirement.cancel() }
        track.mediaType = .track
        track.durationMs = 30_000
        session.streamUrl = URL(fileURLWithPath: directory).appendingPathComponent("silence.wav").absoluteString
        session.isOffline = true
        session.hlsStreamUrl = nil
        session.headers = []
        session.progressOwner = nil
        await state.musicPlayer.playTracks([track], offline: session)
        precondition(retired == [owner] && state.activeVideoSession == nil && state.videoReporter == nil)
        precondition(state.musicPlayer.isPlaying)
        try await socket.send(.string(#"{"command":"pause"}"#))
        try await waitFor("music pause") { !state.musicPlayer.isPlaying }
        precondition(state.musicPlayer.playbackError == nil)
        try await socket.send(.string(#"{"command":"play"}"#))
        try await waitFor("music resume") { state.musicPlayer.isPlaying }
        precondition(video == ["seek_forward"])
        try await PlaybackFixtures.checkMusicHandoff(state.musicPlayer)
    }

    @MainActor
    private static func checkProtectedLinks(_ state: AppState, guest: UserProfile, address: String) async throws {
        let locked = try state.engine.createProfile(name: "Locked", avatarUrl: nil, plexHomeUuid: nil, pin: "1234")
        try await state.switchProfile(identifier: locked.id, pin: "1234")
        try state.engine.addManualServer(server: ServerConnection(
            id: "local", name: "Library", serverType: .plex, baseUrl: address,
            alternateUrls: [], accessToken: "fixture", userId: nil, machineId: "fixture",
            isOwned: true, isOnline: true, profileId: locked.id
        ))
        try await state.switchProfile(identifier: "default", pin: nil)
        let url = URL(string: "cinlum://play?profile=Locked&server=local&id=2")!
        state.handleDeepLink(url)
        try await waitFor("locked profile prompt") { state.pendingLinkProfile?.id == locked.id }
        state.showProfileSwitcher = false
        precondition(state.pendingLinkProfile == nil && state.activeVideoSession == nil)
        state.handleDeepLink(url)
        try await waitFor("second profile prompt") { state.pendingLinkProfile?.id == locked.id }
        try await state.switchProfile(identifier: guest.id, pin: nil)
        precondition(state.pendingLinkProfile == nil && state.activeVideoSession == nil)
        state.showProfileSwitcher = false
        state.handleDeepLink(url)
        try await waitFor("unlock to play") { state.pendingLinkProfile?.id == locked.id }
        do {
            try await state.switchProfile(identifier: locked.id, pin: "0000")
            fatalError("Incorrect fixture PIN accepted")
        } catch CinlumError.Auth { }
        precondition(state.activeProfile?.id == guest.id && state.pendingLinkProfile?.id == locked.id)
        try await state.switchProfile(identifier: locked.id, pin: "1234")
        try await waitFor("original linked movie") { state.activeVideoItem?.id == "2" }
        precondition(state.pendingLinkProfile == nil && !state.showProfileSwitcher)
        precondition(state.videoReporter?.owner.profileID == locked.id)
        precondition(state.activeVideoItem?.serverId == "local")
    }

    private static func configuration(_ environment: [String: String]) -> (String, String, String)? {
        guard let directory = environment["CINLUM_DATA_DIR"],
              !directory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let address = environment["CINLUM_TEST_SERVER"],
              !address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let second = environment["CINLUM_SECOND_SERVER"],
              !second.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return nil
        }
        return (directory, address, second)
    }

    @MainActor
    static func main() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let (directory, address, second) = configuration(environment),
              let busyPort = UInt16(environment["CINLUM_TEST_BUSY_PORT"] ?? ""), busyPort > 0,
              let remotePort = UInt16(environment["CINLUM_TEST_REMOTE_PORT"] ?? ""), remotePort > 0 else {
            fatalError("Run scripts/check-home-loading.sh to configure isolated fixtures")
        }
        for key in ["CINLUM_DATA_DIR", "CINLUM_TEST_SERVER", "CINLUM_SECOND_SERVER"] {
            var invalid = environment
            for value: String? in [nil, "", " \n"] {
                invalid[key] = value
                precondition(configuration(invalid) == nil, "Invalid fixture configuration accepted")
            }
        }
        try await DownloadUpdateFixtures.run()
        ViewFixtures.checkTheme()
        ViewFixtures.checkDiscovery()
        ViewFixtures.checkAdministration()
        try await ViewFixtures.checkAvatars()
        try await PlaybackFixtures.run()
        // A Plex decision must refer to the exact playlist session, including
        // the selected version and percent-encoded metadata path.
        let playlist = URL(string: address + "/prefix/video/:/transcode/universal/start.m3u8?path=%2Flibrary%2Fmetadata%2F1&mediaIndex=1&session=old&X-Plex-Session-Identifier=old&directStream=1&directStreamAudio=1&X-Plex-Token=x%2By%3D")!
        let request = PlexHLS(playlist)!
        precondition(request.playlist == playlist)
        precondition(request.decision.path == "/prefix/video/:/transcode/universal/decision")
        precondition(request.decision.query == playlist.query)
        let retry = PlexHLS(playlist, restarting: true)!
        precondition(retry.decision.query == retry.playlist.query)
        precondition(retry.playlist.absoluteString.contains("path=%2Flibrary%2Fmetadata%2F1&mediaIndex=1"))
        precondition(retry.playlist.absoluteString.contains("directStream=0&directStreamAudio=0&X-Plex-Token=x%2By%3D"))
        let fields = URLComponents(url: retry.playlist, resolvingAgainstBaseURL: false)!.queryItems!
        let newSession = fields.first { $0.name == "session" }!.value!
        precondition(newSession != "old" && fields.first { $0.name == "X-Plex-Session-Identifier" }?.value == newSession)
        precondition(PlexHLS(URL(string: address + "/Videos/1/master.m3u8")!) == nil)
        let engine = try CinlumEngine(dataDir: directory)
        try engine.addManualServer(server: ServerConnection(
            id: "test-server", name: "Test Server", serverType: .plex, baseUrl: address,
            alternateUrls: [], accessToken: "fixture", userId: nil, machineId: "fixture",
            isOwned: true, isOnline: true, profileId: "default"
        ))
        let channels = try await engine.getLiveTvChannels()
        precondition(channels.count == 1 && channels[0].id == "001")
        precondition(channels[0].dvrKey == 28)
        var unassigned = channels[0]
        unassigned.dvrKey = nil
        do {
            _ = try await engine.tunePlexChannel(channel: unassigned)
            fatalError("A channel without a DVR must never tune the first available lineup")
        } catch CinlumError.NotFound { }
        let broadcast = try await engine.tunePlexChannel(channel: channels[0])
        precondition(broadcast.detail?.item.mediaType == .channel && broadcast.detail?.item.title == "News")
        precondition(URL(string: broadcast.session.streamUrl)?.path == "/livetv/sessions/tuner/consumer/index.m3u8")
        precondition(broadcast.session.hlsStreamUrl == broadcast.session.streamUrl)
        let search = try await engine.searchAllServers(query: "Example")
        precondition(search.movies.count == 1 && search.movies[0].alternateCopies.count == 1)
        let grouped = search.movies[0]
        let fallback = try await engine.searchRoomCopies(query: "Example", failedServer: grouped.serverId, failedItem: grouped.id)
        precondition(fallback.movies.count == 1 && fallback.movies[0].id == grouped.alternateCopies[0].itemId)
        precondition(fallback.movies[0].serverId == grouped.serverId && fallback.movies[0].alternateCopies.isEmpty)
        let hd = try await engine.getMediaDetail(serverId: "test-server", itemId: "1")
        ViewFixtures.checkDetails(hd)
        let series = try await engine.getSeriesOverview(serverId: "test-server", itemId: "series")
        precondition(series.item.title == "Dexter" && series.children.map(\.id) == ["season"])
        precondition(series.children.first?.indexNumber == 6)
        do {
            _ = try await engine.getMediaDetail(serverId: "test-server", itemId: "series")
            fatalError("The test server should reject the optional related hubs")
        } catch CinlumError.Network { }
        for preview in [search.movies[0], hd.item] {
            let alternates = await PlaybackVersion.otherCopies(of: hd.item, preview: preview, engine: engine)
            precondition(alternates.failed.isEmpty)
            let choices = PlaybackVersion.choices(for: [hd] + alternates.details)
            precondition(choices.count == 2 && Set(choices.map(\.id)).count == 2, "Version IDs can repeat across libraries")
            let uhd = choices[0]
            precondition(uhd.badges.resolution == "4K" && uhd.detail.item.libraryTitle == "Movies UHD")
            let playback = try await engine.preparePlayback(serverId: uhd.id.server, itemId: uhd.id.item,
                                                            versionId: uhd.id.version, quality: .original)
            precondition(playback.session.isDirectPlay && playback.session.streamUrl.contains("/parts/2/"))
            let hls = URLComponents(string: playback.session.hlsStreamUrl ?? "")
            precondition(hls?.queryItems?.first(where: { $0.name == "mediaIndex" })?.value == "1")
        }
        let state = AppState()
        for _ in 0..<100 {
            if state.checkedServerIds.contains("test-server") { break }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        precondition(state.checkedServerIds.contains("test-server"), "Release home loading never published its result")
        try await checkStagedReports(state, movie: hd.item)
        precondition(state.libraries.count == 1, "Libraries missing from sidebar")
        precondition(state.discoverHubs.count == 3, "Server rows missing")
        precondition(state.serverStatus(state.servers[0]) == "Online")
        state.setSidebarVisible("test-server::1", visible: false)
        precondition(state.visibleLibraries.isEmpty)
        let saved = try engine.getSettings()
        precondition(saved.hiddenSidebarItems.contains("test-server::1"))
        state.setSidebarVisible("test-server::1", visible: true)
        precondition(state.visibleLibraries.count == 1)
        precondition(state.selection == .home, "Home must be the initial destination")
        precondition(state.orderedHomeHubs.count == 2)
        precondition(state.discoveryHubs.count == 1)
        let recommendations = state.discoveryHubs.map(\.id)
        precondition(Set(state.orderedHomeHubs.map(\.id)).isDisjoint(with: recommendations))
        precondition(state.discoveryFeaturedItem?.title == "Recommended Film")
        precondition(state.homeFeaturedItem?.title == "First Blood")
        let visible = state.visibleHomeHubs
        precondition((visible + visible).spotlightItems.map(\.title) == ["First Blood", "Example"])
        let originalOrder = state.orderedHomeHubs.map(\.id)
        state.moveHomeSection(originalOrder[0], by: 1)
        precondition(state.orderedHomeHubs.map(\.id) == originalOrder.reversed())
        state.setHomeSectionVisible(originalOrder[0], visible: false)
        state.setHomeSectionVisible("featured", visible: false)
        precondition(state.visibleHomeHubs.count == 1 && !state.homeFeaturedVisible)
        precondition(state.visibleHomeHubs.spotlightItems.map(\.title) == ["Example"])
        precondition(state.discoveryHubs.map(\.id) == recommendations, "Home layout must not change Discover")
        precondition(state.discoveryFeaturedItem?.title == "Recommended Film")
        let homeSettings = try engine.getSettings()
        precondition(homeSettings.hiddenHomeSections.contains(originalOrder[0]))
        precondition(homeSettings.hiddenHomeSections.contains("featured"))
        precondition(homeSettings.homeSectionOrder == Array(originalOrder.reversed()))
        let restored = AppState()
        precondition(restored.settings.hiddenHomeSections == homeSettings.hiddenHomeSections)
        for _ in 0..<100 {
            if restored.checkedServerIds.contains("test-server") { break }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        precondition(restored.visibleHomeHubs.map(\.id) == state.visibleHomeHubs.map(\.id))
        precondition(restored.orderedHomeHubs.map(\.id) == state.orderedHomeHubs.map(\.id))
        let episode = state.discoverHubs.flatMap(\.items).first { $0.mediaType == .episode }!
        precondition(episode.episodeContext == "Dexter · S05 E05")
        var special = episode
        special.parentIndexNumber = 0
        special.indexNumber = 1
        precondition(special.episodeNumber == "S00 E01")
        special.parentIndexNumber = nil
        precondition(special.episodeNumber == "E01")
        special.indexNumber = nil
        precondition(special.episodeNumber == nil)
        special.mediaType = .movie
        precondition(special.episodeContext == nil)
        state.resetHomeLayout()
        precondition(state.visibleHomeHubs.count == 2 && state.homeFeaturedVisible)
        precondition(state.orderedHomeHubs.map(\.id) == originalOrder)
        for hub in state.orderedHomeHubs { state.setHomeSectionVisible(hub.id, visible: false) }
        precondition(state.visibleHomeHubs.isEmpty && state.discoveryHubs.map(\.id) == recommendations)
        precondition(state.homeFeaturedItem == nil, "Hidden rows must not supply the featured title")
        state.resetHomeLayout()
        try engine.addManualServer(server: ServerConnection(
            id: "second", name: "Another Server", serverType: .plex, baseUrl: second,
            alternateUrls: [], accessToken: "fixture2", userId: nil, machineId: "fixture2",
            isOwned: false, isOnline: true, profileId: "default"
        ))
        state.refreshLocalState()
        await state.refreshAll()
        precondition(Set(state.visibleLibraries.map(state.libraryTitle)) == ["Another Server — Movies", "Test Server — Movies"])
        precondition(state.orderedHomeHubs.count == 3, "One shared Continue Watching and two library rows expected")
        let recent = state.orderedHomeHubs.filter { $0.serverId != nil }
        precondition(Set(recent.map(state.homeTitle)) == ["Recently Added · Another Server — Movies", "Recently Added · Test Server — Movies"])
        state.setHomeSectionVisible(recent[0].id, visible: false)
        state.setSidebarVisible("second::1", visible: false)
        precondition(state.visibleLibraries.map(\.serverId) == ["test-server"])
        precondition(state.visibleHomeHubs.contains { $0.id == recent[1].id })
        var skipSettings = AppState.defaultSettings()
        let chapterData: [(String, Int64, Int64)] = [
            ("Recap", 0, 30_000), ("Intro", 30_000, 90_000),
            ("Episode", 90_000, 2_400_000), ("Credits", 2_400_000, 2_460_000)
        ]
        let chapters = chapterData.enumerated().map { index, span in
            Chapter(id: String(index), title: span.0, startMs: span.1, endMs: span.2, thumbUrl: nil)
        }
        let markers = SkipMarkers.resolve(chapters: chapters, markers: [], durationMs: 2_460_000, isEpisode: true)
        precondition(markers.map(\.kind) == [.recap, .intro, .credits])
        precondition(skipSettings.skipMode(for: .intro) == .showButton)
        precondition(skipSettings.skipMode(for: .recap) == .showButton)
        precondition(SkipMarkers.active(at: 15_000, markers: markers, settings: skipSettings)?.kind == .recap)
        skipSettings.skipRecapMode = .disabled
        precondition(SkipMarkers.active(at: 15_000, markers: markers, settings: skipSettings) == nil)
        skipSettings.autoSkipIntro = true
        precondition(skipSettings.skipMode(for: .intro) == .autoSkip, "Legacy automatic skip must migrate")
        skipSettings.skipIntroMode = .showButton
        precondition(skipSettings.skipMode(for: .intro) == .showButton, "Explicit mode must override legacy toggle")
        let generic = [Chapter(id: "0", title: "Chapter 1", startMs: 0, endMs: 213_213, thumbUrl: nil),
            Chapter(id: "1", title: "Chapter 2", startMs: 213_213, endMs: 3_064_096, thumbUrl: nil)]
        let opening = SkipMarkers.resolve(chapters: generic, markers: [], durationMs: 3_064_096, isEpisode: true)
        precondition(opening.count == 1 && opening[0].kind == .openingChapter && opening[0].endMs == 213_213)
        skipSettings.skipIntroMode = .autoSkip
        precondition(skipSettings.skipMode(for: .openingChapter) == .showButton, "Generic opening must never auto-skip story")
        skipSettings.skipIntroMode = .disabled
        precondition(skipSettings.skipMode(for: .openingChapter) == .disabled)
        precondition(SkipMarkers.resolve(chapters: generic, markers: [], durationMs: 3_064_096, isEpisode: false).isEmpty)
        let serverIntro = MediaMarker(kind: .intro, startMs: 45_000, endMs: 100_000)
        let resolved = SkipMarkers.resolve(chapters: chapters, markers: [serverIntro], durationMs: 2_460_000, isEpisode: true)
        precondition(resolved.filter { $0.kind == .intro } == [serverIntro])
        skipSettings.skipCreditsMode = .disabled
        try engine.saveSettings(settings: skipSettings)
        let restoredSkip = try engine.getSettings()
        precondition(restoredSkip.skipIntroMode == .disabled && restoredSkip.skipCreditsMode == .disabled)
        precondition(state.canManageServer("test-server"))
        precondition(!state.canManageServer("second") && !state.canManageServer("missing"))
        precondition(state.activeProfile?.name == "Default" && state.profiles.count == 1)
        // Both fixtures publish channel 001. The Play action and a deep link
        // must each tune the chosen server without writing library progress.
        await state.tune(channels[0])
        precondition(state.activeVideoItem?.mediaType == .channel)
        precondition(state.activeVideoSession?.streamUrl.hasPrefix(address + "/livetv/") == true)
        state.handleDeepLink(URL(string: "cinlum://live?channel=001&server=second")!)
        for _ in 0..<100 {
            if state.activeVideoItem?.serverId == "second" { break }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        precondition(state.activeVideoItem?.serverId == "second")
        precondition(state.activeVideoSession?.streamUrl.hasPrefix(second + "/livetv/") == true)
        state.videoReporter?.report(1_000, 10_000, "playing")
        await state.videoReporter?.pending?.value
        let guest = try engine.createProfile(name: "Guest", avatarUrl: nil, plexHomeUuid: nil, pin: nil)
        // A failed bind must not persist a misleading enabled preference.
        state.settings.companionRemotePort = busyPort
        state.settings.companionRemoteEnabled = true
        state.saveSettings()
        let failedStart = try state.engine.getSettings()
        precondition(state.pairingCode == nil && !failedStart.companionRemoteEnabled)
        // A preference saved while inactive defers the bind until foreground.
        state.setRemoteForeground(false)
        state.settings.companionRemoteEnabled = true
        state.saveSettings()
        let deferredStart = try state.engine.getSettings()
        precondition(state.pairingCode == nil && deferredStart.companionRemoteEnabled)
        state.setRemoteForeground(true)
        let failedRebind = try state.engine.getSettings()
        precondition(state.pairingCode == nil && !failedRebind.companionRemoteEnabled)
        state.settings.companionRemotePort = remotePort
        state.settings.companionRemoteEnabled = true
        state.saveSettings()
        let firstPairing = state.pairingCode
        precondition(firstPairing != nil)
        state.setRemoteForeground(false)
        precondition(state.pairingCode == nil)
        state.setRemoteForeground(true)
        let foregroundPairing = state.pairingCode
        precondition(foregroundPairing != nil && foregroundPairing != firstPairing)
        try await checkRemote(state, port: remotePort, directory: directory)
        await state.launchPlayback(serverId: "test-server", itemId: "1", quality: .original)
        guard let reporter = state.videoReporter, state.activeVideoSession != nil else {
            fatalError("The original profile did not start playback")
        }
        do {
            try await state.switchProfile(identifier: "missing-profile", pin: nil)
            fatalError("Switched to an unknown profile")
        } catch {
            precondition(state.videoReporter === reporter && state.activeVideoSession != nil)
        }
        guard let original = state.activeVideoItem, let action = state.mediaAction(for: original) else {
            fatalError("Missing original media action")
        }
        reporter.report(12_000, 90_000, "playing")
        state.handleDeepLink(URL(string: "cinlum://open?profile=Guest")!)
        for _ in 0..<100 {
            if state.activeProfile?.id == guest.id { break }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        precondition(state.activeProfile?.id == guest.id)
        precondition(state.pairingCode == nil && !state.settings.companionRemoteEnabled)
        precondition(state.activeVideoSession == nil && state.videoReporter == nil)
        precondition(state.servers.isEmpty && state.libraries.isEmpty && state.discoverHubs.isEmpty)
        precondition(!state.canManageServer("test-server"))
        // Simulate the old player finishing after the guest's identically keyed
        // server is active. The wrapper verifies both writes reached the primary.
        try state.engine.addManualServer(server: ServerConnection(
            id: "test-server", name: "Guest Server", serverType: .plex, baseUrl: second,
            alternateUrls: [], accessToken: "fixture2", userId: nil, machineId: "fixture2",
            isOwned: false, isOnline: true, profileId: guest.id
        ))
        state.refreshLocalState()
        let staleWrite = await state.toggleWatched(original, action: action).value
        await state.enqueue(original, action: action)
        precondition(!staleWrite && state.downloads.isEmpty)
        do {
            try await engine.toggleWatchlistForProfile(profileId: action.owner.profileId, ratingKey: "1", add: true)
            fatalError("Guest accepted the previous profile's watchlist action")
        } catch CinlumError.Auth { }
        reporter.report(15_000, 90_000, "stopped")
        await reporter.pending?.value
        await state.launchPlayback(serverId: "test-server", itemId: "1", quality: .original)
        precondition(state.videoReporter?.owner.profileID == guest.id && state.activeVideoSession != nil)
        try await state.switchProfile(identifier: "default", pin: nil)
        precondition(state.pairingCode != nil && state.pairingCode != foregroundPairing)
        state.settings.companionRemoteEnabled = false
        state.saveSettings()
        precondition(state.pairingCode == nil)
        precondition(state.activeVideoSession == nil && state.videoReporter == nil)
        precondition(state.servers.count == 2 && state.libraries.count == 2)
        precondition(state.canManageServer("test-server") && !state.canManageServer("second"))
        try await checkProtectedLinks(state, guest: guest, address: address)
        print("Optimized Swift home, playback, paired Remote, profile, protected link and layout checks passed")
    }
}
