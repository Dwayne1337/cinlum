import Combine
import Foundation
import SwiftUI

enum CinlumStorage {
    static var directory: URL {
        if let path = ProcessInfo.processInfo.environment["CINLUM_DATA_DIR"], !path.isEmpty {
            return URL(fileURLWithPath: path, isDirectory: true)
        }
        #if os(tvOS)
        // tvOS permits local files in Caches, not Application Support.
        let root = URL.cachesDirectory
        #else
        let root = URL.applicationSupportDirectory
        #endif
        return URL(fileURLWithPath: resolveAppleDataDirectory(root: root.path), isDirectory: true)
    }
}

enum SidebarDestination: Hashable {
    case home
    case discover
    case explore
    case search
    case library(String) // "\(serverId)::\(libraryId)"
    case playlists
    case liveTV
    case downloads
    case watchTogether
    case settings
}

@MainActor
final class AppState: ObservableObject {
    let engine: CinlumEngine

    @Published var selection: SidebarDestination? = .home
    @Published var profiles: [UserProfile] = []
    @Published var activeProfile: UserProfile?
    @Published private(set) var profileRevision = UUID()
    @Published var profileAvatarRevision = UUID()
    @Published var servers: [ServerConnection] = []
    @Published var plexAccounts: [LinkedPlexAccount] = []
    @Published var editingPlexAccount: LinkedPlexAccount?
    @Published var homeRevision = UUID()
    @Published var libraries: [LibrarySection] = []
    @Published var discoverHubs: [Hub] = []
    @Published var exploreRows: [CatalogRow] = []
    @Published var liveChannels: [LiveTvChannel] = []
    @Published var dvrRecordings: [DvrRecording] = []
    @Published var downloads: [DownloadItem] = []
    @Published var syncRules: [SyncRule] = []
    @Published var settings: AppSettings

    @Published var checkedServerIds: Set<String> = []
    @Published var serverErrors: [String: String] = [:]
    @Published var showSidebarCustomization = false
    private var homeSnapshots: [String: ServerHomeSnapshot] = [:]
    private var homeProfileId: String?
    private var homeRefreshToken = UUID()
    private var statusPollTask: Task<Void, Never>?

    @Published var isLoadingDiscover = false
    private var exploreID = UUID()
    @Published var isLoadingExplore = false
    @Published var errorBanner: String?

    @Published var showAddServerSheet = false
    @Published var showProfileSwitcher = false

    // Active Video Player Overlay
    private var launchID = UUID()
    private var switchingProfile = false
    @Published private(set) var videoID = UUID()
    private(set) var videoReporter: PlaybackReporter?
    @Published var activeVideoItem: MediaItem?
    @Published var activeVideoSession: PlaybackSessionInfo?
    @Published var activeVideoDetail: MediaDetail?

    // Copy Picker for deduplicated Continue Watching
    @Published var copyPickerItem: MediaItem?

    // Music Engine
    let musicPlayer = MusicPlayerEngine()

    @Published private(set) var pairingCode: String?
    let videoCommands = PassthroughSubject<String, Never>()
    private var remoteTask: Task<Void, Never>?
    private var remoteForeground = true

    // Watch Together
    @Published var watchTogetherState: WatchTogetherRoomState?
    private var wtPollTask: Task<Void, Never>?

    init() {
        do {
            self.engine = try CinlumEngine(dataDir: CinlumStorage.directory.path)
            self.settings = (try? engine.getSettings()) ?? Self.defaultSettings()
        } catch {
            fatalError("Failed to initialize CinlumEngine: \(error)")
        }
        musicPlayer.configure(engine: engine)
        Task {
            await bootstrap()
        }
    }

    static func defaultSettings() -> AppSettings {
        AppSettings(
            playbackDefaults: PlaybackDefaults(
                zoom: 1, fit: .fit, speed: 1, volume: 1,
                audioDelayMs: 0, subtitleDelayMs: 0, subtitlePosition: 100,
                brightness: 0, contrast: 0, saturation: 0, gamma: 0,
                miniPlayerWidth: 400
            ),
            themeMode: .system,
            accentHex: "#E5A00D",
            forceTvMode: false,
            cornerSpotlightBackdrop: true,
            languageCode: "en",
            transcodeQuality: .original,
            audioQuality: .original,
            hdrEnabled: true,
            hardwareDecoding: true,
            refreshRateMatching: false,
            audioPassthrough: false,
            audioChannelLimit: .auto,
            centerChannelBoost: false,
            loudnessNormalization: false,
            autoPlayNext: true,
            autoSkipIntro: false,
            autoSkipCredits: false,
            ambientLighting: false,
            shaderPreset: "none",
            subtitleFontSize: 42,
            subtitleColorHex: "#FFFFFF",
            subtitleBgOpacity: 0.45,
            rememberTracksPerTitle: true,
            discordRpcEnabled: false,
            companionRemoteEnabled: false,
            companionRemotePort: 48632,
            watchTogetherRelayUrl: "wss://relay.openwatch.party",
            downloadDirectory: "",
            dvrTargetLibraryId: nil,
            traktClientId: nil,
            traktToken: nil,
            simklToken: nil,
            malToken: nil,
            anilistToken: nil,
            seerrUrl: nil,
            seerrApiKey: nil,
            mdblistApiKey: nil,
            hotkeys: [],
            hiddenSidebarItems: [],
            sidebarLibraryOrder: [],
            hiddenHomeSections: [],
            homeSectionOrder: [],
            skipIntroMode: nil,
            skipRecapMode: nil,
            skipCreditsMode: nil,
            autoSkipDelaySeconds: nil
        )
    }

    func bootstrap() async {
        refreshLocalState()
        if activeProfile == nil && !profiles.isEmpty {
            showProfileSwitcher = true
        } else if servers.isEmpty && profiles.count == 1 {
            showAddServerSheet = true
        } else {
            restoreCachedHome()
            await refreshAll()
            // Offline watch sync must not delay the first screen.
            Task { _ = try? await engine.syncOfflineWatchStates() }
        }
        statusPollTask = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(nanoseconds: 30_000_000_000) } catch { break }
                guard let self else { break }
                if !self.servers.isEmpty { await self.refreshAll() }
            }
        }
    }

    func switchProfile(identifier: String, pin: String?) async throws {
        guard !switchingProfile else { throw CinlumError.InvalidInput(message: "Profile change already in progress.") }
        switchingProfile = true
        defer { switchingProfile = false }
        _ = try await engine.switchProfileAuthenticated(identifier: identifier, pin: pin)
        refreshLocalState()
    }

    func refreshLocalState() {
        let previousProfile = activeProfile?.id
        profiles = (try? engine.listProfiles()) ?? []
        activeProfile = try? engine.activeProfile()
        musicPlayer.profileID = activeProfile?.id
        if previousProfile != activeProfile?.id {
            if previousProfile != nil {
                retireVideo()
                copyPickerItem = nil
                musicPlayer.stop()
                selection = .home
            }
            profileRevision = UUID()
            watchTogetherState = nil
            wtPollTask?.cancel()
            wtPollTask = nil
        }
        plexAccounts = (try? engine.linkedPlexAccounts()) ?? []
        let nextServers = (try? engine.listServers()) ?? []
        if !nextServers.elementsEqual(servers, by: { $0.id == $1.id && $0.accessToken == $1.accessToken && $0.baseUrl == $1.baseUrl }) || activeProfile?.id != homeProfileId {
            homeRevision = UUID()
            homeRefreshToken = UUID()
            isLoadingDiscover = false
            checkedServerIds = []
            serverErrors = [:]
            servers = nextServers
            homeProfileId = activeProfile?.id
            exploreID = UUID()
            isLoadingExplore = false
            exploreRows = []; liveChannels = []; dvrRecordings = []
            restoreCachedHome()
        } else {
            servers = zip(nextServers, servers).map { server, previous in
                var updated = server
                updated.isOnline = previous.isOnline
                return updated
            }
        }
        downloads = (try? engine.listDownloads()) ?? []
        syncRules = (try? engine.listSyncRules()) ?? []
        settings = (try? engine.getSettings()) ?? Self.defaultSettings()
        reconcileRemote()
    }

    func canManageServer(_ id: String) -> Bool {
        servers.contains { $0.id == id && $0.serverType == .plex && $0.isOwned }
    }

    func sourceName(_ serverID: String, fallback: String) -> String {
        guard let link = plexAccounts.first(where: { $0.serverIds.contains(serverID) }) else { return fallback }
        return "\(fallback) · \(link.accountName) / \(link.memberName)"
    }

    func libraryTitle(_ library: LibrarySection) -> String {
        "\(sourceName(library.serverId, fallback: library.serverName)) — \(library.title)"
    }

    func librarySource(_ library: LibrarySection) -> String {
        let name = library.serverName
        let matches = servers.filter { $0.name.localizedCaseInsensitiveCompare(name) == .orderedSame }
        guard matches.count > 1 else { return name }
        let provider = String(describing: library.serverType).capitalized
        if matches.filter({ $0.serverType == library.serverType }).count == 1 { return "\(provider) · \(name)" }
        if let link = plexAccounts.first(where: { $0.serverIds.contains(library.serverId) }) {
            let sameMember = plexAccounts.filter { $0.memberName == link.memberName }.count > 1
            return "\(sameMember ? link.accountName : link.memberName) · \(name)"
        }
        return name
    }

    func recentLibrary(_ hub: Hub) -> LibrarySection? {
        guard let id = hub.serverId else { return nil }
        return libraries.first { $0.serverId == id && hub.id == "recent_library:\(id):\($0.id)" }
    }

    func homeTitle(_ hub: Hub) -> String {
        guard let library = recentLibrary(hub) else { return hub.title }
        return "Recently Added · \(libraryTitle(library))"
    }

    func didConnectServer() {
        showAddServerSheet = false
        selection = .home
        Task { await refreshAll() }
    }

    var visibleLibraries: [LibrarySection] {
        let order = settings.sidebarLibraryOrder
        return libraries.filter { !settings.hiddenSidebarItems.contains(libraryKey($0)) }.sorted {
            let a = order.firstIndex(of: libraryKey($0)) ?? Int.max
            let b = order.firstIndex(of: libraryKey($1)) ?? Int.max
            return a == b ? $0.title.localizedStandardCompare($1.title) == .orderedAscending : a < b
        }
    }

    func libraryKey(_ library: LibrarySection) -> String { "\(library.serverId)::\(library.id)" }
    func sidebarVisible(_ key: String) -> Bool { !settings.hiddenSidebarItems.contains(key) }
    func setSidebarVisible(_ key: String, visible: Bool) {
        settings.hiddenSidebarItems.removeAll { $0 == key }
        if !visible { settings.hiddenSidebarItems.append(key) }
        if case .library(let selected) = selection, selected == key && !visible { selection = .home }
        saveSettings()
    }

    var orderedHomeHubs: [Hub] {
        let order = settings.homeSectionOrder
        return discoverHubs.filter(\.isHomeSection).enumerated().sorted {
            let a = order.firstIndex(of: $0.element.id) ?? Int.max
            let b = order.firstIndex(of: $1.element.id) ?? Int.max
            return a == b ? $0.offset < $1.offset : a < b
        }.map(\.element)
    }

    var discoveryHubs: [Hub] { discoverHubs.filter { !$0.isHomeSection } }

    var homeFeaturedItem: MediaItem? {
        visibleHomeHubs.lazy.compactMap { $0.items.first }.first
    }

    var discoveryFeaturedItem: MediaItem? { discoveryHubs.first?.items.first }

    var visibleHomeHubs: [Hub] {
        orderedHomeHubs.filter { homeSectionVisible($0.id) }
    }

    var homeFeaturedVisible: Bool { homeSectionVisible("featured") }

    func homeSectionVisible(_ id: String) -> Bool { !settings.hiddenHomeSections.contains(id) }

    func setHomeSectionVisible(_ id: String, visible: Bool) {
        settings.hiddenHomeSections.removeAll { $0 == id }
        if !visible { settings.hiddenHomeSections.append(id) }
        saveSettings()
    }

    func moveHomeSection(_ id: String, by offset: Int) {
        let hubs = orderedHomeHubs
        guard let index = hubs.firstIndex(where: { $0.id == id }), hubs.indices.contains(index + offset) else { return }
        var order = hubs.map(\.id)
        order.swapAt(index, index + offset)
        // Preserve preferences for temporarily absent sections, e.g. from an offline server.
        settings.homeSectionOrder = order + settings.homeSectionOrder.filter { !order.contains($0) }
        saveSettings()
    }

    func resetHomeLayout() {
        settings.hiddenHomeSections = []
        settings.homeSectionOrder = []
        saveSettings()
    }

    func serverStatus(_ server: ServerConnection) -> String {
        if !checkedServerIds.contains(server.id) { return "Checking…" }
        if !server.isOnline { return "Offline" }
        return serverErrors[server.id] == nil ? "Online" : "Limited access"
    }

    private func restoreCachedHome() {
        homeSnapshots = Dictionary(uniqueKeysWithValues: ((try? engine.getCachedHome()) ?? []).map { ($0.server.id, $0) })
        rebuildHome()
    }

    private func rebuildHome() {
        let snapshots = servers.compactMap { homeSnapshots[$0.id] }
        libraries = snapshots.flatMap(\.libraries)
        discoverHubs = engine.mergeHomeHubs(hubs: snapshots.flatMap(\.hubs))
    }

    func refreshAll() async {
        // Coalesce refresh-button, playback-close and timer requests.
        guard !isLoadingDiscover else { return }
        let token = homeRefreshToken
        let requestedServers = servers
        isLoadingDiscover = true
        defer { if token == homeRefreshToken { isLoadingDiscover = false } }
        let refreshes = requestedServers.map { server in
            Task { @MainActor in
                do {
                    let home = try await engine.getServerHome(serverId: server.id)
                    guard token == homeRefreshToken, let index = servers.firstIndex(where: { $0.id == server.id }) else { return }
                    homeSnapshots[server.id] = home
                    servers[index] = home.server
                    serverErrors[server.id] = home.error
                } catch {
                    guard token == homeRefreshToken, let index = servers.firstIndex(where: { $0.id == server.id }) else { return }
                    serverErrors[server.id] = error.userFacingMessage
                    servers[index].isOnline = false
                }
                checkedServerIds.insert(server.id)
                rebuildHome()
            }
        }
        for refresh in refreshes { await refresh.value }
        downloads = (try? engine.listDownloads()) ?? []
    }

    func refreshExplore() async {
        let request = UUID()
        exploreID = request
        isLoadingExplore = true
        defer { if request == exploreID { isLoadingExplore = false } }
        let revision = homeRevision
        let rows = (try? await engine.getExploreRows()) ?? []
        if request == exploreID, revision == homeRevision { exploreRows = rows }
    }

    func refreshLiveTV() async {
        let revision = homeRevision
        async let chTask = try? engine.getLiveTvChannels()
        async let dvrTask = try? engine.getDvrRecordings()
        let (channels, recordings) = await (chTask, dvrTask)
        guard revision == homeRevision else { return }
        liveChannels = channels ?? []
        dvrRecordings = recordings ?? []
    }

    func setRemoteForeground(_ foreground: Bool) {
        remoteForeground = foreground
        reconcileRemote()
    }

    private func reconcileRemote() {
        let revision = profileRevision
        remoteTask?.cancel()
        remoteTask = nil
        let enabled = remoteForeground && settings.companionRemoteEnabled &&
            activeProfile != nil && activeProfile?.id == (try? engine.activeProfile().id)
        do {
            pairingCode = try engine.configureCompanionRemote(enabled: enabled, port: settings.companionRemotePort)
        } catch {
            pairingCode = nil
            engine.setCompanionRemoteEnabled(enabled: false, port: settings.companionRemotePort)
            settings.companionRemoteEnabled = false
            errorBanner = "Companion Remote could not start. \(error.userFacingMessage)"
        }
        guard pairingCode != nil else { return }
        remoteTask = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
                guard let self, !Task.isCancelled, self.profileRevision == revision else { return }
                for command in self.engine.drainRemoteCommands() {
                    if self.activeVideoSession != nil {
                        self.videoCommands.send(command)
                    } else {
                        self.musicPlayer.receiveRemote(command)
                    }
                }
            }
        }
    }

    func saveSettings() {
        guard activeProfile?.id == (try? engine.activeProfile().id) else { return }
        reconcileRemote()
        do {
            try engine.saveSettings(settings: settings)
        } catch {
            if pairingCode != nil {
                settings.companionRemoteEnabled = false
                reconcileRemote()
            }
            errorBanner = "Failed to save settings: \(error.userFacingMessage)"
        }
    }

    func playMusicCollection(_ children: [MediaItem]) async {
        let revision = profileRevision
        do { try await musicPlayer.playCollection(children) }
        catch { if revision == profileRevision { errorBanner = error.userFacingMessage } }
    }

    func enqueue(_ item: MediaItem, versionID: String? = nil) async {
        let revision = profileRevision
        do {
            _ = try await engine.enqueueDownloadVersion(item: item, versionId: versionID)
            if revision == profileRevision { downloads = try engine.listDownloads() }
        } catch { if revision == profileRevision { errorBanner = error.userFacingMessage } }
    }

    func playMedia(_ item: MediaItem, versionId: String? = nil, forceQuality: TranscodeQuality? = nil) async {
        if !item.alternateCopies.isEmpty && versionId == nil {
            launchID = UUID()
            copyPickerItem = item
            return
        }
        await launchPlayback(serverId: item.serverId, itemId: item.id, item: item, versionId: versionId, quality: forceQuality ?? settings.transcodeQuality)
    }

    func tune(_ channel: LiveTvChannel) async {
        await launchPlayback(serverId: channel.serverId, itemId: channel.id, live: channel)
    }

    func launchPlayback(
        serverId: String,
        itemId: String,
        item: MediaItem? = nil,
        versionId: String? = nil,
        quality: TranscodeQuality? = nil,
        downloadID: String? = nil,
        live: LiveTvChannel? = nil
    ) async {
        let request = UUID()
        launchID = request
        guard let profile = activeProfile?.id, (try? engine.activeProfile().id) == profile else { return }
        do {
            if let item, item.mediaType == .track {
                await musicPlayer.playTracks([item], startIndex: 0)
                return
            }
            // Prepare once: a show or season can resolve to a different item.
            // Use that episode for the player, progress and Watch Together.
            let prepared: PreparedPlayback
            var offlineItem: MediaItem?
            if let downloadID {
                guard let (row, session) = DownloadItem.offlineSession(id: downloadID, profile: profile,
                    rows: try engine.listDownloads(), readable: {
                        (try? $0.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true &&
                            FileManager.default.isReadableFile(atPath: $0.path)
                    }), row.serverId == serverId, row.itemId == itemId else {
                    throw CinlumError.NotFound(message: "This downloaded file is missing. Download this version again.")
                }
                offlineItem = downloadedItem(serverId, itemId, row: row)
                prepared = PreparedPlayback(detail: nil, session: session)
            } else if let live {
                guard let server = servers.first(where: { $0.id == live.serverId }) else {
                    throw CinlumError.NotFound(message: "Channel server unavailable.")
                }
                if live.requiresPlexTune(provider: server.serverType) {
                    prepared = try await engine.tunePlexChannel(channel: live)
                } else {
                    prepared = try await engine.preparePlayback(serverId: serverId, itemId: itemId,
                        versionId: nil, quality: settings.transcodeQuality)
                }
            } else {
                prepared = try await engine.preparePlayback(serverId: serverId, itemId: itemId,
                    versionId: versionId, quality: quality ?? settings.transcodeQuality)
            }
            guard request == launchID, !Task.isCancelled, (try? engine.activeProfile().id) == profile else { return }
            let session = prepared.session
            guard let resolvedItem = prepared.detail?.item ?? offlineItem ?? item ?? downloadedItem(serverId, itemId) else {
                errorBanner = "This download is no longer available."
                return
            }
            if resolvedItem.mediaType == .track {
                await musicPlayer.playTracks([resolvedItem], offline: session.isOffline ? session : nil)
                return
            }
            if musicPlayer.isPlaying { musicPlayer.togglePlayPause() }
            videoID = request
            let owner = PlaybackOwner(profileID: profile, serverID: resolvedItem.serverId, itemID: resolvedItem.id)
            videoReporter = live == nil && resolvedItem.mediaType != .channel
                ? PlaybackReporter(owner: owner, engine: engine)
                : PlaybackReporter(owner: owner) { _, _, _, _ in }
            activeVideoDetail = prepared.detail
            activeVideoItem = resolvedItem
            activeVideoSession = session

            // If hosting a Watch Together room, share this media with the room
            if let wt = watchTogetherState, wt.isConnected {
                if wt.isHost {
                    engine.wtSetMedia(item: resolvedItem, versionId: session.versionId, positionMs: session.resumePositionMs)
                } else {
                    engine.wtReportStatus(playerState: "ready", matchState: "matched")
                }
            }

            engine.updateDiscordPresence(
                title: resolvedItem.title,
                subtitle: resolvedItem.grandparentTitle ?? resolvedItem.subtitle,
                isPlaying: true,
                remainingSecs: max(0, (resolvedItem.durationMs - session.resumePositionMs) / 1000)
            )
        } catch {
            guard request == launchID, !Task.isCancelled else { return }
            errorBanner = "Playback failed: \(error.userFacingMessage)"
        }
    }

    private func downloadedItem(_ serverId: String, _ itemId: String, row: DownloadItem? = nil) -> MediaItem? {
        guard let download = row ?? downloads.first(where: { $0.serverId == serverId && $0.itemId == itemId && $0.status == .completed }) else { return nil }
        let server = servers.first(where: { $0.id == serverId })
        return MediaItem(
            libraryTitle: nil, id: itemId, serverId: serverId, serverName: server?.name ?? "Offline",
            serverType: server?.serverType ?? .plex, mediaType: download.mediaType, title: download.title,
            sortTitle: nil, subtitle: download.subtitle, summary: nil, tagline: nil, year: nil,
            contentRating: nil, rating: nil, audienceRating: nil, durationMs: 0, viewOffsetMs: 0,
            isWatched: false, isFavorite: false, thumbUrl: download.thumbUrl, artUrl: nil,
            clearLogoUrl: nil, parentId: nil, parentTitle: nil, grandparentId: nil, grandparentTitle: nil,
            indexNumber: nil, parentIndexNumber: nil, childCount: nil, leafCount: nil, viewedLeafCount: nil,
            studio: nil, genres: [], badges: .init(resolution: nil, isHdr: false, isDolbyVision: false,
                audioCodec: nil, audioChannels: nil, isAtmos: false),
            externalIds: .init(tmdb: nil, tvdb: nil, imdb: nil, plexGuid: nil), addedAt: nil, alternateCopies: []
        )
    }

    private func retireVideo() {
        launchID = UUID()
        videoID = UUID()
        videoReporter = nil
        activeVideoSession = nil
        activeVideoItem = nil
        activeVideoDetail = nil
        engine.clearDiscordPresence()
    }

    func closeVideoPlayer() {
        retireVideo()
        if watchTogetherState?.isConnected == true {
            engine.wtReportStatus(playerState: "idle", matchState: nil)
        }
        Task { await refreshAll() }
    }

    func openRoomMedia(_ room: WatchTogetherRoomState) async {
        // 1. Direct Cinlum server+item match if the host shared from a server we also have
        if let sid = room.cinlumServerId, let iid = room.cinlumItemId,
           servers.contains(where: { $0.id == sid }) {
            await launchPlayback(serverId: sid, itemId: iid)
            return
        }
        // 2. Otherwise search all connected servers by title / external IDs
        let query = room.currentTitle ?? room.currentExternalIds?.imdb ?? ""
        guard !query.isEmpty else { return }
        if let res = try? await engine.searchAllServers(query: query) {
            let candidates = res.movies + res.episodes + res.shows
            let match = candidates.first(where: { item in
                if let ext = room.currentExternalIds {
                    if let imdb = ext.imdb, item.externalIds.imdb == imdb { return true }
                    if let tmdb = ext.tmdb, item.externalIds.tmdb == tmdb { return true }
                    if let tvdb = ext.tvdb, item.externalIds.tvdb == tvdb { return true }
                }
                return item.title.caseInsensitiveCompare(query) == .orderedSame
            }) ?? candidates.first
            if let match {
                await launchPlayback(serverId: match.serverId, itemId: match.id, item: match)
            } else {
                errorBanner = "Could not find a local copy of \"\(query)\" on your connected servers."
            }
        }
    }

    func handleDeepLink(_ url: URL) {
        if url.scheme?.lowercased() == "cinlum" {
            switch url.host?.lowercased() {
            case "admin":
                closeVideoPlayer()
                selection = .settings
                return
            case "stop":
                closeVideoPlayer()
                musicPlayer.stop()
                return
            default:
                break
            }
        }
        guard let action = try? engine.parseDeepLink(rawUrl: url.absoluteString) else { return }
        Task {
            switch action {
            case .open(let profile):
                if let p = profile {
                    do { try await switchProfile(identifier: p, pin: nil) }
                    catch { errorBanner = error.userFacingMessage; showProfileSwitcher = true; return }
                    await refreshAll()
                }
            case .playItem(let serverId, let itemId, let profile):
                if let p = profile {
                    do { try await switchProfile(identifier: p, pin: nil) }
                    catch { errorBanner = error.userFacingMessage; showProfileSwitcher = true; return }
                }
                await launchPlayback(serverId: serverId, itemId: itemId)
            case .playByExternalId(_, let tmdb, let tvdb, let imdb, _, _, let profile):
                if let p = profile {
                    do { try await switchProfile(identifier: p, pin: nil) }
                    catch { errorBanner = error.userFacingMessage; showProfileSwitcher = true; return }
                }
                let q = imdb ?? tmdb ?? tvdb ?? ""
                if !q.isEmpty, let res = try? await engine.searchAllServers(query: q) {
                    if let first = res.movies.first ?? res.shows.first {
                        await launchPlayback(serverId: first.serverId, itemId: first.id, item: first)
                    }
                }
            case .tuneLiveChannel(let channel, let server, _, let profile):
                if let p = profile {
                    do { try await switchProfile(identifier: p, pin: nil) }
                    catch { errorBanner = error.userFacingMessage; showProfileSwitcher = true; return }
                }
                selection = .liveTV
                let request = UUID()
                launchID = request
                await refreshLiveTV()
                guard launchID == request else { return }
                if let match = LiveTvChannel.matching(channel, server: server, in: liveChannels) {
                    await tune(match)
                } else {
                    errorBanner = "This live channel is unavailable on the requested server."
                }
            }
        }
    }

    func startWatchTogetherPolling() {
        wtPollTask?.cancel()
        wtPollTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 500_000_000)
                watchTogetherState = engine.wtState()
            }
        }
    }

    func stopWatchTogetherPolling() {
        wtPollTask?.cancel()
        wtPollTask = nil
        watchTogetherState = nil
    }
}
