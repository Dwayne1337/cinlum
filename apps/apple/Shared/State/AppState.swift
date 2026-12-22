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

/// The server sheet owns one cancellable sign-in attempt at a time.
struct ServerAuthSession {
    var plexPin: PlexPinAuth?
    var plexLink: PlexLink?
    var protectedMember: UserProfile?
    var memberPIN = ""
    var isPollingPlex = false
    var scanTask: Task<Void, Never>?
    var task: Task<Void, Never>?
    var isConnecting = false
    var quickConnect: QuickConnectState?

    mutating func cancel() {
        scanTask?.cancel()
        task?.cancel()
        self = Self()
    }
}

/// SwiftUI can reuse the same view storage for another library.
@MainActor
final class LibraryShuffle {
    private(set) var libraryID: String?
    var task: Task<Void, Never>?

    func show(_ id: String?) {
        guard id != libraryID else { return }
        task?.cancel()
        task = nil
        libraryID = id
    }

    func accepts(_ id: String) -> Bool { libraryID == id && !Task.isCancelled }
}

private struct PlaybackSceneKey: EnvironmentKey {
    static let defaultValue: UUID? = nil
}

extension EnvironmentValues {
    var playbackScene: UUID? {
        get { self[PlaybackSceneKey.self] }
        set { self[PlaybackSceneKey.self] = newValue }
    }
}

/// One transport is shared by the app. A disconnected window cannot install
/// a late preparation result or dismiss a different window's presentation.
struct PlaybackScenes {
    private var connected = Set<UUID>()
    private(set) var owner: UUID?

    mutating func connect(_ id: UUID) { connected.insert(id) }
    mutating func disconnect(_ id: UUID) { connected.remove(id) }
    func accepts(_ scene: UUID?) -> Bool { scene.map(connected.contains) ?? true }
    mutating func present(in scene: UUID?) { owner = scene }
    func owns(_ scene: UUID) -> Bool { owner == scene }
}

enum SidebarDestination: Hashable {
    case home
    case discover
    case explore
    case watchlist
    case search
    case libraries
    case library(String) // "\(serverId)::\(libraryId)"
    case playlists
    case liveTV
    case downloads
    case watchTogether
    case settings

    func tvTab(hidden: [String]) -> SidebarDestination {
        switch self {
        case .home, .libraries, .settings: return self
        case .library, .playlists: return .libraries
        case .downloads: return .home
        case .discover: return hidden.contains("discover") ? .home : self
        case .watchlist: return hidden.contains("watchlist") ? .home : self
        case .explore: return hidden.contains("explore") ? .home : self
        case .search: return hidden.contains("search") ? .home : self
        case .liveTV: return hidden.contains("liveTV") ? .home : self
        case .watchTogether: return hidden.contains("watchTogether") ? .home : self
        }
    }

    var libraryPath: [SidebarDestination] {
        switch self {
        case .discover, .playlists, .liveTV, .downloads, .watchTogether, .explore, .library: return [self]
        default: return []
        }
    }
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
    @Published private(set) var exploreResult: ExploreResult?
    @Published private(set) var exploreFailed = false
    @Published private(set) var pendingRequests = Set<SeerrTarget.Reservation>()
    @Published var liveChannels: [LiveTvChannel] = []
    // nil means the entire request failed. Use the same publication order
    // for the warning and link lookup, including overlapping view refreshes.
    @Published private var failedLineupServers: Set<String>? = []
    var incompleteLineup: Bool { failedLineupServers?.isEmpty != true }
    private var lineupRequest = 0
    private var publishedLineup = 0
    private var lineupCoverage = [Int: LiveTVCoverage]()
    private var pendingLineups = Set<Int>()
    @Published private(set) var dvr = RecordingSchedule()
    @Published private(set) var refreshingLiveTV = false
    // The lineup and schedule settle together, including partial responses.
    var waitingForLineup: Bool { liveChannels.isEmpty && (refreshingLiveTV || !dvr.loaded) }
    @Published var downloads: [DownloadItem] = []
    @Published private(set) var pendingDownloads = Set<String>()
    @Published var syncRules: [SyncRule] = []
    @Published private(set) var seerrRevision = UUID()
    @Published private(set) var seerrNeedsSave = false
    @Published var settings: AppSettings {
        didSet {
            musicPlayer.updateSettings(settings, replacing: oldValue)
            if oldValue.discordRpcEnabled && !settings.discordRpcEnabled {
                engine.clearDiscordPresence()
            }
            if !settings.sameSeerrConfiguration(as: oldValue) {
                seerrNeedsSave = true
                invalidateSeerr()
            }
        }
    }

    private func invalidateSeerr() {
        seerrRevision = UUID()
        invalidateExplore()
    }

    private func invalidateExplore() {
        exploreTask?.cancel()
        exploreTask = nil
        exploreResult = nil
        exploreFailed = false
    }

    @Published var checkedServerIds: Set<String> = []
    @Published var serverErrors: [String: String] = [:]
    @Published var showSidebarCustomization = false
    private var homeSnapshots: [String: ServerHomeSnapshot] = [:]
    // A Home response can contain cached rows on partial failure, or be
    // older than the manual change even when it arrives afterwards.
    @Published private var favoriteChanges: [String: Bool] = [:]
    private var watchedChanges = [String: [String: (id: UUID, watched: Bool)]]()
    private var homeProfileId: String?
    private var homeRefreshToken = UUID()
    private var followUpRefresh = false
    private var replayRevision: UUID?
    private var statusPollTask: Task<Void, Never>?

    @Published var isLoadingDiscover = false
    @Published private var exploreTask: Task<Void, Never>?
    var isLoadingExplore: Bool { exploreTask != nil }
    @Published var errorBanner: String?

    @Published var showAddServerSheet = false
    @Published var showProfileSwitcher = false {
        didSet { if !showProfileSwitcher { cancelPendingLink() } }
    }
    private var pendingLink: (profileID: String, action: DeepLinkAction, scene: UUID?)?
    var pendingLinkProfile: UserProfile? { profiles.first { $0.id == pendingLink?.profileID } }

    func cancelPendingLink() { pendingLink = nil }

    private(set) var playbackScenes = PlaybackScenes()
    private(set) var copyPickerScene: UUID?
    let retiringVideo = PassthroughSubject<UUID, Never>()

    func connectScene(_ scene: UUID) { playbackScenes.connect(scene) }

    func disconnectScene(_ scene: UUID) {
        playbackScenes.disconnect(scene)
        musicPlayer.disconnectScene(scene)
        if copyPickerScene == scene { copyPickerItem = nil }
        if pendingLink?.scene == scene { cancelPendingLink() }
        if playbackScenes.owns(scene) { retireVideo() }
    }

    // Active Video Player Overlay
    private(set) var linkTask: Task<Void, Never>?
    private var launchID = UUID()
    private var matchedEpoch: RoomEpoch?
    private var pendingOffset: RoomEpoch?
    private var roomLaunchID: UUID?
    private var pendingPublication: RoomPublication?
    private(set) var roomSharingWarning: String?
    private var roomPlayerPhase: RoomPlayerPhase = .opening
    private var pendingPosition: Int64 = 0
    let roomUpdates = PassthroughSubject<RoomUpdate, Never>()
    let playerMessages = PassthroughSubject<String, Never>()
    private var switchingProfile = false
    private var profileSwitchWaiters = [CheckedContinuation<Void, Never>]()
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
    private var savedRemote: (enabled: Bool, port: UInt16)

    // Watch Together
    @Published var watchTogetherState: WatchTogetherRoomState?
    @Published private var pendingRoomRequest: UInt64?
    var isConnectingRoom: Bool { pendingRoomRequest != nil }
    private var wtPollTask: Task<Void, Never>?

    init(engine: CinlumEngine, settings: AppSettings) {
        self.engine = engine
        self.settings = settings
        savedRemote = (settings.companionRemoteEnabled, settings.companionRemotePort)
        musicPlayer.acceptsScene = { [weak self] in self?.playbackScenes.accepts($0) == true }
        musicPlayer.willPlay = { [weak self] in
            guard let self else { return }
            if self.activeVideoSession != nil {
                self.retireVideo()
            } else {
                self.launchID = UUID()
            }
        }
    }

    convenience init() {
        do {
            let engine = try CinlumEngine(dataDir: CinlumStorage.directory.path)
            self.init(engine: engine, settings: (try? engine.getSettings()) ?? Self.defaultSettings())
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
            cacheAhead: .automatic,
            cacheBehind: .mib50,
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
            disabledPlexTimelineProxies: [],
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
            seerrHttpAllowedUrl: nil,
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
            #if os(iOS)
            showAddServerSheet = UIDevice.current.userInterfaceIdiom != .phone
            #else
            showAddServerSheet = true
            #endif
        } else {
            restoreCachedHome()
            await refreshAll()
            // Offline watch sync must not delay the first screen.
            retryWatchUpdates()
        }
        statusPollTask = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(nanoseconds: 30_000_000_000) } catch { break }
                guard let self else { break }
                if !self.servers.isEmpty {
                    self.retryWatchUpdates()
                    await self.refreshAll()
                }
            }
        }
    }

    // The core replays only queued rows matching the active provider account.
    // Avoid stacking timer requests while a provider is still responding.
    private func retryWatchUpdates() {
        let revision = profileRevision
        guard replayRevision != revision, let profile = activeProfile?.id else { return }
        replayRevision = revision
        Task {
            defer { if replayRevision == revision { replayRevision = nil } }
            guard profileRevision == revision, activeProfile?.id == (try? engine.activeProfile().id) else { return }
            _ = try? await engine.syncOfflineWatchStatesForProfile(profileId: profile)
        }
    }

    func switchProfile(identifier: String, pin: String?) async throws {
        guard !switchingProfile else { throw CinlumError.InvalidInput(message: "Profile change already in progress.") }
        switchingProfile = true
        defer {
            switchingProfile = false
            for waiter in profileSwitchWaiters { waiter.resume() }
            profileSwitchWaiters.removeAll()
        }
        if let pendingLink, identifier != pendingLink.profileID,
           pendingLinkProfile?.name.caseInsensitiveCompare(identifier) != .orderedSame {
            cancelPendingLink()
        }
        let unlocked = try await engine.switchProfileAuthenticated(identifier: identifier, pin: pin)
        refreshLocalState()
        guard let link = pendingLink else { return }
        cancelPendingLink()
        guard unlocked.id == link.profileID, unlocked.id == activeProfile?.id, !Task.isCancelled else { return }
        showProfileSwitcher = false
        linkTask = Task {
            guard !Task.isCancelled, activeProfile?.id == link.profileID else { return }
            await performLink(link.action, scene: link.scene)
        }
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
            invalidateSeerr()
            watchTogetherState = nil
            pendingRoomRequest = nil
            wtPollTask?.cancel()
            wtPollTask = nil
        }
        plexAccounts = (try? engine.linkedPlexAccounts()) ?? []
        let nextServers = (try? engine.listServers()) ?? []
        if !nextServers.elementsEqual(servers, by: { $0.id == $1.id && $0.accessToken == $1.accessToken && $0.baseUrl == $1.baseUrl }) || activeProfile?.id != homeProfileId {
            homeRevision = UUID()
            homeRefreshToken = UUID()
            favoriteChanges.removeAll()
            watchedChanges.removeAll()
            isLoadingDiscover = false
            followUpRefresh = false
            checkedServerIds = []
            serverErrors = [:]
            servers = nextServers
            homeProfileId = activeProfile?.id
            invalidateExplore()
            liveChannels = []
            dvr = RecordingSchedule()
            pendingLineups.removeAll()
            lineupCoverage.removeAll()
            refreshingLiveTV = false
            failedLineupServers = []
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
        savedRemote = (settings.companionRemoteEnabled, settings.companionRemotePort)
        seerrNeedsSave = false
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

    func didConnectServer(revision: UUID) -> Bool {
        guard revision == profileRevision else { return false }
        refreshLocalState()
        guard revision == profileRevision else { return false }
        // The connection may already have committed when its sheet closed.
        Task {
            guard revision == profileRevision else { return }
            await refreshAll(afterWrite: true)
        }
        guard !Task.isCancelled else { return false }
        showAddServerSheet = false
        selection = .home
        return true
    }

    var visibleLibraries: [LibrarySection] {
        orderedLibraries.filter { sidebarVisible(libraryKey($0)) }
    }

    var orderedLibraries: [LibrarySection] {
        let order = settings.sidebarLibraryOrder
        return libraries.sorted {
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
        settings.homeSectionOrder = settings.homeSectionOrder.swapping(
            id, with: hubs[index + offset].id, visible: hubs.map(\.id))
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
        var hubs = engine.mergeHomeHubs(hubs: snapshots.flatMap(\.hubs))
        if !watchedChanges.isEmpty {
            for hub in hubs.indices {
                for index in hubs[hub].items.indices {
                    let item = hubs[hub].items[index]
                    if let change = watchedChanges[item.serverId]?[item.id] {
                        hubs[hub].items[index].isWatched = change.watched
                    }
                }
            }
        }
        discoverHubs = hubs
    }

    func refreshAll(afterWrite: Bool = false) async {
        guard !isLoadingDiscover else {
            if afterWrite { followUpRefresh = true }
            return
        }
        let token = homeRefreshToken
        isLoadingDiscover = true
        repeat {
            followUpRefresh = false
            await refreshServers(token: token)
            guard token == homeRefreshToken else { return }
        } while followUpRefresh
        isLoadingDiscover = false
    }

    private func refreshServers(token: UUID) async {
        let refreshes = servers.map { server in
            Task { @MainActor in
                do {
                    let changes = watchedChanges[server.id]
                    let home = try await engine.getServerHome(serverId: server.id)
                    guard token == homeRefreshToken, let index = servers.firstIndex(where: { $0.id == server.id }) else { return }
                    if home.error == nil, let changes {
                        for (item, change) in changes where watchedChanges[server.id]?[item]?.id == change.id {
                            watchedChanges[server.id]?[item] = nil
                        }
                        if watchedChanges[server.id]?.isEmpty == true { watchedChanges[server.id] = nil }
                    }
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
        guard token == homeRefreshToken else { return }
        refreshDownloads()
    }

    func pauseDownload(_ row: DownloadItem) {
        do {
            try engine.pauseDownloadChecked(downloadId: row.id)
            refreshDownloads()
        } catch { errorBanner = error.userFacingMessage }
    }

    func refreshSyncRules() {
        guard let rows = try? engine.listSyncRules(), rows != syncRules else { return }
        syncRules = rows
    }

    func refreshDownloads() {
        guard let rows = try? engine.listDownloads(), rows != downloads else { return }
        downloads = rows
    }

    func refreshExplore() async {
        if let exploreTask {
            await exploreTask.value
            return
        }
        // The shared catalog outlives any one window's .task.
        let home = homeRevision
        let configuration = seerrRevision
        let task = Task { [weak self, engine] in
            let result = try? await engine.getExploreResult()
            guard let self, !Task.isCancelled, self.homeRevision == home,
                  self.seerrRevision == configuration else { return }
            self.exploreFailed = result?.failedRowIds.isEmpty != true
            self.exploreResult = result
            self.exploreTask = nil
        }
        exploreTask = task
        await task.value
    }

    func beginSeerrRequest(_ target: SeerrTarget) -> Bool {
        pendingRequests.insert(target.reservation).inserted
    }

    func finishSeerrRequest(_ target: SeerrTarget) {
        pendingRequests.remove(target.reservation)
    }

    @discardableResult
    func refreshLiveTV() async -> [LiveTvChannel] {
        let revision = homeRevision
        lineupRequest += 1
        let request = lineupRequest
        pendingLineups.insert(request)
        refreshingLiveTV = true
        defer {
            pendingLineups.remove(request)
            let oldest = pendingLineups.min() ?? .max
            lineupCoverage = lineupCoverage.filter { $0.key > oldest }
            refreshingLiveTV = pendingLineups.contains { $0 > publishedLineup }
        }
        async let chTask = try? engine.getLiveTvLineup()
        async let dvrTask = try? engine.getDvrSchedule()
        let (lineup, schedule) = await (chTask, dvrTask)
        guard revision == homeRevision, !Task.isCancelled else { return [] }
        // Warnings belong to the latest completed request. Rows belong to
        // the latest successful request for their server or tuner.
        let newer = lineupCoverage.compactMap { $0.key > request ? $0.value : nil }
        lineupCoverage[request] = LiveTVCoverage(lineup, schedule)
        dvr.apply(schedule, newer: newer)
        if let lineup {
            liveChannels = lineup.retainingFailedChannels(from: liveChannels, newer: newer)
        }
        if request > publishedLineup {
            publishedLineup = request
            failedLineupServers = lineup.map { Set($0.failedServerIds) }
        }
        return liveChannels
    }

    func setRemoteForeground(_ foreground: Bool) {
        remoteForeground = foreground
        reconcileRemote()
        if activeVideoSession != nil { reconcileRoomPlayer() }
    }

    private func reconcileRemote() {
        let revision = profileRevision
        remoteTask?.cancel()
        remoteTask = nil
        let enabled = remoteForeground && savedRemote.enabled &&
            activeProfile != nil && activeProfile?.id == (try? engine.activeProfile().id)
        do {
            pairingCode = try engine.configureCompanionRemote(enabled: enabled, port: savedRemote.port)
        } catch {
            pairingCode = nil
            engine.setCompanionRemoteEnabled(enabled: false, port: savedRemote.port)
            savedRemote.enabled = false
            settings.companionRemoteEnabled = false
            errorBanner = "Companion Remote could not start. \(error.userFacingMessage)"
            // Foreground and startup also rebind without a Settings view to save the change.
            guard let owner = activeProfile?.id else { return }
            do {
                var saved = try engine.getSettings()
                guard saved.companionRemoteEnabled, saved.companionRemotePort == savedRemote.port,
                      try engine.activeProfile().id == owner else { return }
                saved.companionRemoteEnabled = false
                try engine.saveSettings(settings: saved)
            } catch {
                errorBanner = "Companion Remote could not start or save its disabled state. \(error.userFacingMessage)"
            }
            return
        }
        guard pairingCode != nil else { return }
        remoteTask = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
                guard let self, !Task.isCancelled, self.profileRevision == revision else { return }
                for command in self.engine.drainRemoteCommands() {
                    let room = self.engine.wtState()
                    if self.activeVideoSession != nil {
                        guard CompanionAction.permitsTransport(in: room, matches: self.isCurrentMedia) else { continue }
                        self.videoCommands.send(command)
                    } else if VideoAuthority(room) != .guest {
                        self.musicPlayer.receiveRemote(command)
                    }
                }
            }
        }
    }

    func saveSettings() {
        guard let owner = activeProfile?.id, owner == (try? engine.activeProfile().id) else { return }
        do {
            try engine.saveSettings(settings: settings)
            if seerrNeedsSave { seerrNeedsSave = false }
            let remote = (enabled: settings.companionRemoteEnabled, port: settings.companionRemotePort)
            if remote != savedRemote || (remote.enabled && pairingCode == nil) {
                savedRemote = remote
                reconcileRemote()
            }
        } catch {
            // Keep the paired listener and its code until a write succeeds.
            settings.companionRemoteEnabled = savedRemote.enabled
            settings.companionRemotePort = savedRemote.port
            errorBanner = "Failed to save settings: \(error.userFacingMessage)"
        }
    }

    struct PlaybackIntent {
        let id: UUID
        let scene: UUID?
        let revision: UUID
    }

    func reservePlayback(in scene: UUID?) -> PlaybackIntent? {
        guard playbackScenes.accepts(scene) else { return nil }
        launchID = UUID()
        return PlaybackIntent(id: launchID, scene: scene, revision: profileRevision)
    }

    func isCurrent(_ intent: PlaybackIntent) -> Bool {
        intent.id == launchID && intent.revision == profileRevision &&
            playbackScenes.accepts(intent.scene) && !Task.isCancelled
    }

    func startInstantMix(for item: MediaItem, scene: UUID?) -> Task<Void, Never>? {
        guard let intent = reservePlayback(in: scene) else { return nil }
        return musicPlayer.startInstantMix(for: item, scene: scene) { [weak self] in
            self?.isCurrent(intent) == true
        }
    }

    private func playMusicCollection(_ item: MediaItem, children: [MediaItem]?, intent: PlaybackIntent) async {
        do {
            let entries: [MediaItem]
            if let children {
                entries = children
            } else {
                entries = try await engine.getMediaDetail(serverId: item.serverId, itemId: item.id).children
            }
            guard isCurrent(intent) else { return }
            try await musicPlayer.playCollection(entries, scene: intent.scene) { self.isCurrent(intent) }
        } catch {
            if isCurrent(intent) { errorBanner = error.userFacingMessage }
        }
    }

    struct MediaAction {
        let revision: UUID
        let owner: ProgressOwner
    }

    // Capture at the button press. A Task can first run after another scene switches profiles.
    func mediaAction(for item: MediaItem) -> MediaAction? {
        guard let server = servers.first(where: { $0.id == item.serverId && $0.profileId == activeProfile?.id }) else {
            errorBanner = "This server is no longer available."
            return nil
        }
        return MediaAction(revision: profileRevision, owner: engine.mediaActionOwner(server: server))
    }

    func isFavorite(_ item: MediaItem) -> Bool {
        favoriteChanges[item.scopedID] ?? item.isFavorite
    }

    func toggleFavorite(_ item: MediaItem) {
        guard let action = mediaAction(for: item) else { return }
        let favorite = !isFavorite(item)
        Task {
            do {
                try await engine.setFavoriteForOwner(owner: action.owner, itemId: item.id, favorite: favorite)
                guard action.revision == profileRevision else { return }
                favoriteChanges[item.scopedID] = favorite
                await refreshAll(afterWrite: true)
            } catch {
                if action.revision == profileRevision { errorBanner = error.userFacingMessage }
            }
        }
    }

    func toggleWatched(_ item: MediaItem, action: MediaAction) -> Task<Bool, Never> {
        setWatched(!item.isWatched, for: item, action: action)
    }

    func setWatched(_ watched: Bool, for item: MediaItem, action: MediaAction) -> Task<Bool, Never> {
        let home = homeRevision
        let staged = PlaybackReporter.stage { [engine] in
            try engine.stageWatchedReport(owner: action.owner, itemId: item.id, watched: watched)
        }
        return PlaybackReporter.enqueueWatchedChange { [self] in
            let report = await staged.value
            guard action.revision == profileRevision, action.owner.serverId == item.serverId else { return false }
            do {
                try await engine.deliverPlaybackReport(report: report.get())
            } catch CinlumError.WatchedChangeAccepted(let message) {
                if action.revision == profileRevision { errorBanner = message }
            } catch {
                if action.revision == profileRevision { errorBanner = error.userFacingMessage }
                return false
            }
            PlaybackReporter.watchedChanged(provider: action.owner, item: item.id)
            guard action.revision == profileRevision else { return false }
            if home == homeRevision {
                watchedChanges[item.serverId, default: [:]][item.id] = (UUID(), watched)
                var updated = item
                updated.isWatched = watched
                var hubs = discoverHubs
                for hub in hubs.indices { hubs[hub].items.updateWatched(updated) }
                discoverHubs = hubs
            }
            return true
        }
    }

    // A row may be visible in several windows while core resolves its edition.
    func beginDownloadAction(_ row: DownloadItem) -> Bool {
        guard row.profileId == activeProfile?.id, downloads.contains(where: {
            $0.id == row.id && $0.profileId == row.profileId && $0.canResume
        }) else { return false }
        return pendingDownloads.insert(row.id).inserted
    }

    func finishDownloadAction(_ row: DownloadItem) {
        pendingDownloads.remove(row.id)
    }

    func enqueue(_ item: MediaItem, action: MediaAction, versionID: String? = nil) async {
        guard action.revision == profileRevision, action.owner.serverId == item.serverId else { return }
        do {
            let entries: [MediaItem]
            if item.mediaType == .album {
                let detail = try await engine.getMediaDetail(serverId: item.serverId, itemId: item.id)
                entries = detail.children.filter { $0.mediaType == .track && $0.serverId == item.serverId }
                guard !entries.isEmpty else { throw CinlumError.NotFound(message: "No tracks found.") }
            } else {
                entries = [item]
            }
            await enqueueEntries(entries, action: action, versionID: item.mediaType == .album ? nil : versionID)
        } catch { if action.revision == profileRevision { errorBanner = error.userFacingMessage } }
    }

    func enqueueSeason(_ season: MediaItem, episodes: [MediaItem], action: MediaAction) async {
        await enqueueEntries(season.seasonEpisodes(in: episodes), action: action, versionID: nil)
    }

    private func enqueueEntries(_ entries: [MediaItem], action: MediaAction, versionID: String?) async {
        var failures = 0
        var lastError = ""
        for entry in entries {
            guard action.revision == profileRevision, action.owner.serverId == entry.serverId, !Task.isCancelled else { return }
            do {
                _ = try await engine.enqueueDownloadForProfile(profileId: action.owner.profileId, item: entry,
                                                              versionId: versionID)
            } catch {
                failures += 1
                lastError = error.userFacingMessage
            }
            guard action.revision == profileRevision else { return }
            refreshDownloads()
        }
        if failures > 0 {
            let kind = entries.first?.mediaType == .episode ? "episodes" : "tracks"
            errorBanner = entries.count == 1 ? lastError : "Could not queue \(failures) of \(entries.count) \(kind). \(lastError)"
        }
    }

    func addToWatchlist(_ key: String) {
        Task { [profileRevision] in await setWatchlist(key, add: true, revision: profileRevision) }
    }

    func setWatchlist(_ key: String, add: Bool, revision: UUID) async {
        guard revision == profileRevision else { return }
        guard let profile = activeProfile?.id else { return }
        do {
            try await engine.toggleWatchlistForProfile(profileId: profile, ratingKey: key, add: add)
            guard revision == profileRevision else { return }
            await refreshExplore()
        } catch {
            if revision == profileRevision { errorBanner = error.userFacingMessage }
        }
    }

    func playMedia(_ item: MediaItem, versionId: String? = nil, forceQuality: TranscodeQuality? = nil,
                   scene: UUID? = nil, collectionChildren: [MediaItem]? = nil) async {
        guard playbackScenes.accepts(scene) else { return }
        if item.mediaType == .artist || item.mediaType == .album {
            guard let intent = reservePlayback(in: scene) else { return }
            await playMusicCollection(item, children: collectionChildren, intent: intent)
            return
        }
        if !item.alternateCopies.isEmpty && versionId == nil {
            launchID = UUID()
            copyPickerScene = scene
            copyPickerItem = item
            return
        }
        await launchPlayback(serverId: item.serverId, itemId: item.id, item: item, versionId: versionId, quality: forceQuality ?? settings.transcodeQuality, scene: scene)
    }

    func tune(_ channel: LiveTvChannel, scene: UUID? = nil) async {
        await launchPlayback(serverId: channel.serverId, itemId: channel.id, live: channel, scene: scene)
    }

    func advanceVideo(_ next: MediaItem, from current: UUID) async {
        let authority = VideoAuthority(engine.wtState())
        guard videoID == current, authority.permitsAdvance else { return }
        await launchPlayback(serverId: next.serverId, itemId: next.id, item: next, advancing: authority, scene: playbackScenes.owner)
    }

    func launchPlayback(
        serverId: String,
        itemId: String,
        item: MediaItem? = nil,
        versionId: String? = nil,
        fromBeginning: Bool = false,
        quality: TranscodeQuality? = nil,
        downloadID: String? = nil,
        live: LiveTvChannel? = nil,
        roomEpoch: RoomEpoch? = nil,
        advancing: VideoAuthority? = nil,
        scene: UUID? = nil
    ) async {
        guard let intent = reservePlayback(in: scene) else { return }
        let request = intent.id
        if roomEpoch != nil || advancing != nil { roomLaunchID = request }
        defer { if roomLaunchID == request { roomLaunchID = nil } }
        guard let profile = activeProfile?.id, (try? engine.activeProfile().id) == profile else { return }
        do {
            if let item, item.mediaType == .track, downloadID == nil {
                await musicPlayer.playTracks([item], versionID: versionId, scene: scene)
                return
            }
            // Prepare once: a show or season can resolve to a different item.
            // Use that episode for the player, progress and Watch Together.
            let resume = PlaybackReporter.beginResumeRead()
            let prepared: PreparedPlayback
            var offlineItem: MediaItem?
            if let downloadID {
                guard let (row, session) = DownloadItem.offlineSession(id: downloadID, profile: profile,
                    rows: try engine.listDownloads(), resume: { owner, item in
                        engine.downloadResumePosition(owner: owner, itemId: item)
                    }, readable: {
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
            guard isCurrent(intent), activeProfile?.id == profile, (try? engine.activeProfile().id) == profile else { return }
            var session = prepared.session
            if session.isOffline, offlineItem == nil {
                let row = try engine.listDownloads().first {
                    $0.serverId == serverId && $0.itemId == itemId && $0.status == .completed &&
                    $0.localPath.map { URL(fileURLWithPath: $0).standardizedFileURL } == URL(string: session.streamUrl)?.standardizedFileURL
                }
                if let row { offlineItem = downloadedItem(serverId, itemId, row: row) }
            }
            guard var resolvedItem = prepared.detail?.item ?? item ?? offlineItem else {
                throw CinlumError.NotFound(message: "This download is no longer available.")
            }
            if let offlineItem, offlineItem.durationMs > 0 { resolvedItem.durationMs = offlineItem.durationMs }
            let room = engine.wtState()
            if let advancing, !advancing.permitsAdvance || advancing != VideoAuthority(room) { return }
            if let roomEpoch {
                guard let room, roomEpoch.isCurrent(room) else { return }
                guard room.matches(resolvedItem, version: session.versionId, allowTitle: true) else {
                    if item == nil {
                        await searchRoomCopy(room, request: request, scene: scene)
                    } else { reportMismatch(roomEpoch) }
                    return
                }
            }
            if resolvedItem.mediaType == .track {
                await musicPlayer.playTracks([resolvedItem], versionID: versionId,
                    offline: session.isOffline ? session : nil, resume: resume, scene: scene)
                return
            }
            var sharingWarning: String?
            if roomEpoch == nil, let room, room.isConnected, room.isHost, resolvedItem.mediaType == .episode {
                do {
                    resolvedItem.grandparentTitle = try roomEpisodeSeries(item: resolvedItem)
                } catch {
                    // The new overlay will present this after the previous player retires.
                    sharingWarning = error.userFacingMessage
                }
            }
            if activeVideoSession != nil {
                retiringVideo.send(videoID)
                engine.clearDiscordPresence()
            }
            musicPlayer.yieldToVideo()
            if live == nil && resolvedItem.mediaType != .channel {
                if fromBeginning {
                    session.resumePositionMs = 0
                } else {
                    resume.apply(to: &session, profile: profile, server: resolvedItem.serverId, item: resolvedItem.id)
                }
            }
            playbackScenes.present(in: scene)
            pendingOffset = nil
            videoID = request
            let owner = PlaybackOwner(profileID: profile, serverID: resolvedItem.serverId, itemID: resolvedItem.id,
                provider: live == nil && resolvedItem.mediaType != .channel ? session.progressOwner : nil)
            videoReporter = PlaybackReporter(owner: owner, engine: engine)
            videoReporter?.activity = { [weak self] activity, position, duration in
                guard let self, self.videoID == request, let item = self.activeVideoItem,
                      self.settings.discordRpcEnabled else { return }
                if activity == .stopped {
                    self.engine.clearDiscordPresence()
                    return
                }
                let playing = activity == .playing
                let remaining = playing && duration > 0 ? max(0, duration - max(0, position)) / 1000 : nil
                self.engine.updateDiscordPresence(title: item.title, subtitle: item.grandparentTitle ?? item.subtitle,
                    isPlaying: playing, remainingSecs: remaining)
            }
            roomSharingWarning = sharingWarning
            activeVideoDetail = prepared.detail
            activeVideoItem = resolvedItem
            activeVideoSession = session

            // If hosting a Watch Together room, share this media with the room
            matchedEpoch = nil
            pendingPublication = nil
            roomPlayerPhase = .opening
            pendingPosition = session.resumePositionMs
            // Plex tuner sessions cannot be opened through a guest's ordinary item lookup.
            let localTune = resolvedItem.mediaType == .channel && resolvedItem.serverType == .plex
            if let wt = room, wt.isConnected, !localTune, sharingWarning == nil {
                if wt.isHost && roomEpoch == nil {
                    pendingPublication = RoomPublication(epoch: RoomEpoch(wt), video: videoID)
                    reconcileRoomPlayer()
                } else if roomEpoch != nil || wt.matches(resolvedItem, version: session.versionId) {
                    matchedEpoch = RoomEpoch(wt)
                    reconcileRoomPlayer()
                } else {
                    reportRoomPhase(.failed, epoch: RoomEpoch(wt))
                }
            }
        } catch {
            guard !(error is CancellationError), isCurrent(intent), activeProfile?.id == profile,
                  (try? engine.activeProfile().id) == profile, roomEpoch?.isCurrent(engine.wtState()) != false else { return }
            if let roomEpoch, item == nil, let room = engine.wtState(), roomEpoch.isCurrent(room) {
                await searchRoomCopy(room, request: request, scene: scene)
                return
            }
            if let roomEpoch { reportRoomPhase(.failed, epoch: roomEpoch) }
            errorBanner = "Playback failed: \(error.userFacingMessage)"
        }
    }

    private func downloadedItem(_ serverId: String, _ itemId: String, row download: DownloadItem) -> MediaItem {
        let server = servers.first(where: { $0.id == serverId })
        return MediaItem(
            libraryTitle: nil, id: itemId, serverId: serverId, serverName: server?.name ?? "Offline",
            serverType: server?.serverType ?? .plex, mediaType: download.mediaType, title: download.title,
            sortTitle: nil, subtitle: download.subtitle, summary: nil, tagline: nil, year: nil,
            contentRating: nil, rating: nil, audienceRating: nil, durationMs: download.durationMs, viewOffsetMs: 0,
            isWatched: false, isFavorite: false, thumbUrl: download.thumbUrl, artUrl: nil,
            squareArtUrl: nil, clearLogoUrl: nil, parentId: nil, parentTitle: nil, grandparentId: nil, grandparentTitle: nil,
            indexNumber: nil, parentIndexNumber: nil, childCount: nil, leafCount: nil, viewedLeafCount: nil,
            studio: nil, genres: [], badges: .init(resolution: nil, isHdr: false, isDolbyVision: false,
                audioCodec: nil, audioChannels: nil, isAtmos: false),
            externalIds: .init(tmdb: nil, tvdb: nil, imdb: nil, plexGuid: nil), addedAt: nil, alternateCopies: []
        )
    }

    private func reportIdleVideo() {
        guard let room = engine.wtState(), room.isConnected else { return }
        let available = roomPlayerPhase != .failed && isCurrentMedia(room)
        reportRoomPhase(available ? .opening : .failed, epoch: RoomEpoch(room))
    }

    private func retireVideo() {
        if activeVideoSession != nil {
            reportIdleVideo()
            retiringVideo.send(videoID)
        }
        playbackScenes.present(in: nil)
        musicPlayer.releaseVideoTransport()
        launchID = UUID()
        pendingOffset = nil
        videoID = UUID()
        videoReporter = nil
        roomSharingWarning = nil
        pendingPublication = nil
        matchedEpoch = nil
        activeVideoSession = nil
        activeVideoItem = nil
        activeVideoDetail = nil
        engine.clearDiscordPresence()
    }

    func closeVideoPlayer(video: UUID? = nil) {
        if let video, video != videoID { return }
        linkTask?.cancel()
        retireVideo()
    }

    func finishVideo(_ reporter: PlaybackReporter) async {
        await reporter.finish()
        guard activeVideoSession == nil, activeProfile?.id == reporter.owner.profileID else { return }
        await refreshAll(afterWrite: true)
    }

    func sampleRoomPosition(_ position: Int64, video: UUID) {
        guard pendingPublication?.video == video, videoID == video else { return }
        pendingPosition = position
    }

    func adjustRoomOffset(_ delta: Int64?, in displayedRoom: WatchTogetherRoomState) {
        let epoch = RoomEpoch(displayedRoom)
        guard let current = engine.wtState(), epoch.isCurrent(current) else { return }
        engine.wtSetOffset(offsetMs: delta.map { current.localOffsetMs + $0 } ?? 0)
        watchTogetherState = engine.wtState()
        guard let room = watchTogetherState, epoch.isCurrent(room), isCurrentMedia(room) else { return }
        pendingOffset = epoch
        sendRoomUpdate(room)
    }

    private func sendRoomUpdate(_ room: WatchTogetherRoomState) {
        // A buffering or background player may skip the immediate update.
        // Retry with the latest room position until the player seeks.
        if pendingOffset?.isCurrent(room) == false { pendingOffset = nil }
        roomUpdates.send(RoomUpdate(room: room, offsetChanged: pendingOffset != nil))
    }

    func didApplyRoomOffset(_ update: RoomUpdate, video: UUID) {
        guard videoID == video, update.offsetChanged, pendingOffset?.isCurrent(update.room) == true else { return }
        pendingOffset = nil
    }

    func updateRoomPlayer(_ phase: RoomPlayerPhase, duration: Int64, position: Int64, video: UUID) {
        guard videoID == video, activeVideoSession != nil else { return }
        guard phase != roomPlayerPhase || pendingPublication != nil else { return }
        roomPlayerPhase = phase
        pendingPosition = position
        if pendingPublication != nil, duration > 0 { activeVideoItem?.durationMs = duration }
        reconcileRoomPlayer()
    }

    private func reportRoomPhase(_ phase: RoomPlayerPhase, epoch: RoomEpoch) {
        guard epoch.isCurrent(engine.wtState()) else { return }
        let status = phase.status
        _ = engine.wtReportStatusForEpoch(roomCode: epoch.code, relayUrl: epoch.relay, selfPeerId: epoch.peer,
                                          mediaEpoch: epoch.epoch,
                                          playerState: status.player, matchState: status.match)
    }

    private func reconcileRoomPlayer(polling: Bool = false) {
        guard remoteForeground else { reportIdleVideo(); return }
        let phase = roomPlayerPhase
        if var pending = pendingPublication {
            guard let room = engine.wtState(), room.isHost, pending.epoch.isCurrent(room), pending.video == videoID,
                  let item = activeVideoItem, let session = activeVideoSession else {
                pendingPublication = nil
                return
            }
            guard phase == .ready, !session.isOffline || item.durationMs > 0 else {
                if !polling { reportRoomPhase(phase == .failed ? .failed : .opening, epoch: pending.epoch) }
                return
            }
            guard pending.beginAttempt(room: room, currentVideo: videoID, polling: polling) else { return }
            let epoch = pending.epoch
            do {
                if try engine.wtSetMediaForEpoch(roomCode: epoch.code, relayUrl: epoch.relay, selfPeerId: epoch.peer,
                    mediaEpoch: epoch.epoch, item: item, versionId: session.shareableVersion, positionMs: pendingPosition) {
                    pendingPublication = nil
                } else {
                    pendingPublication = pending
                    if pending.exhausted {
                        playerMessages.send("Could not share this video. Reopen it to try again.")
                    }
                }
            } catch {
                pendingPublication = nil
                playerMessages.send(error.userFacingMessage)
            }
        } else if let matchedEpoch {
            reportRoomPhase(phase, epoch: matchedEpoch)
        }
    }

    func roomStart(for video: UUID) -> RoomPlaybackStart? {
        guard videoID == video, remoteForeground, let matchedEpoch, let room = engine.wtState(),
              matchedEpoch.isCurrent(room), isCurrentMedia(room) else { return nil }
        return RoomPlaybackStart(room, duration: activeVideoItem?.durationMs ?? 0)
    }

    func transport(in room: WatchTogetherRoomState?) -> RoomTransport {
        RoomTransport(room, matches: isCurrentMedia)
    }

    var canControlRoom: Bool {
        guard let room = engine.wtState(), room.isConnected, room.canControl else { return false }
        return isCurrentMedia(room)
    }

    func permitsAutomaticSkip(video: UUID) -> Bool {
        guard remoteForeground, videoID == video else { return false }
        let room = engine.wtState()
        return VideoAuthority(room).permitsAutomaticSkip(matched: matchedEpoch) &&
            (room?.isConnected != true || canControlRoom)
    }

    private func isCurrentMedia(_ room: WatchTogetherRoomState) -> Bool {
        guard pendingPublication == nil, roomSharingWarning == nil,
              let item = activeVideoItem, let session = activeVideoSession else { return false }
        return room.matches(item, version: session.versionId, allowTitle: matchedEpoch == RoomEpoch(room))
    }

    private func reportMismatch(_ epoch: RoomEpoch) {
        reportRoomPhase(.failed, epoch: epoch)
        let message = "No matching copy for this room. Open Watch Together to choose your copy."
        if activeVideoSession == nil { errorBanner = message } else { playerMessages.send(message) }
    }

    func openRoomMedia(_ room: WatchTogetherRoomState, scene: UUID? = nil) async {
        let epoch = RoomEpoch(room)
        guard !Task.isCancelled, epoch.isCurrent(engine.wtState()),
              let intent = reservePlayback(in: scene) else { return }
        let request = intent.id
        roomLaunchID = request
        defer { if roomLaunchID == request { roomLaunchID = nil } }
        if let sid = room.cinlumServerId, let iid = room.cinlumItemId,
           servers.contains(where: { $0.id == sid }) ||
            (try? engine.completedDownload(serverId: sid, itemId: iid, versionId: room.cinlumVersionId)) != nil {
            await launchPlayback(serverId: sid, itemId: iid, versionId: room.cinlumVersionId, roomEpoch: epoch, scene: scene)
            return
        }
        await searchRoomCopy(room, request: request, scene: scene)
    }

    private func searchRoomCopy(_ room: WatchTogetherRoomState, request: UUID, scene: UUID?) async {
        let epoch = RoomEpoch(room)
        guard launchID == request, playbackScenes.accepts(scene), !Task.isCancelled, epoch.isCurrent(engine.wtState()) else { return }
        guard let query = room.mediaSearchQuery else { reportMismatch(epoch); return }
        let results: SearchResults?
        if let server = room.cinlumServerId, let item = room.cinlumItemId {
            results = try? await engine.searchRoomCopies(query: query, failedServer: server, failedItem: item)
        } else {
            results = try? await engine.searchAllServers(query: query)
        }
        guard launchID == request, playbackScenes.accepts(scene), !Task.isCancelled, epoch.isCurrent(engine.wtState()) else { return }
        let alternatives = results.map { $0.movies + $0.episodes } ?? []
        guard let match = room.bestCopy(in: alternatives) else {
            reportMismatch(epoch)
            return
        }
        await launchPlayback(serverId: match.serverId, itemId: match.id, item: match, roomEpoch: epoch, scene: scene)
    }

    private func resolveLink(type: MediaType, ids: ExternalIds, scene: UUID?) async {
        let request = UUID()
        launchID = request
        let keys = [ids.imdb, ids.tmdb, ids.tvdb, ids.plexGuid].compactMap { $0 }.filter { !$0.isEmpty }
        guard let query = keys.first else { errorBanner = "This link has no media identifier."; return }
        func verified(_ item: MediaItem) -> Bool {
            item.mediaType == type && ids.compare(to: item.externalIds) == .verified
        }
        let results = try? await engine.searchAllServers(query: query)
        guard launchID == request, !Task.isCancelled, playbackScenes.accepts(scene) else { return }
        if let results, let item = (results.movies + results.shows).first(where: verified) {
            await launchPlayback(serverId: item.serverId, itemId: item.id, item: item, scene: scene)
            return
        }
        // Some providers only search titles. Check nested library metadata
        // and distinguish a complete miss from an unavailable server or page.
        let discovery = try? await engine.getLibraryDiscovery()
        guard launchID == request, !Task.isCancelled, playbackScenes.accepts(scene) else { return }
        // The metadata scan covers the same servers even when search failed.
        var incomplete = discovery?.complete != true
        for section in discovery?.sections ?? libraries where section.kind == .mixed || section.kind == (type == .movie ? .movies : .shows) {
            let query = LibraryQuery(serverId: section.serverId, libraryId: section.id, sortBy: "title",
                sortDescending: false, unwatchedOnly: false, favoritesOnly: false, genre: nil, year: nil,
                letter: nil, folderMode: false, folderId: nil, offset: 0, limit: 120)
            let page = try? await engine.getCompleteLibrary(query: query)
            guard launchID == request, !Task.isCancelled, playbackScenes.accepts(scene) else { return }
            guard let page else { incomplete = true; continue }
            if let item = page.items.first(where: verified) {
                await launchPlayback(serverId: item.serverId, itemId: item.id, item: item, scene: scene)
                return
            }
        }
        errorBanner = incomplete
            ? "The title lookup was incomplete. Some libraries could not be checked. Try again."
            : "No matching title for this link was found in your libraries."
    }

    func handleDeepLink(_ url: URL, scene: UUID? = nil) {
        cancelPendingLink()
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
        linkTask?.cancel()
        let action: DeepLinkAction
        do {
            action = try engine.parseDeepLink(rawUrl: url.absoluteString)
        } catch {
            errorBanner = error.userFacingMessage
            return
        }
        if let message = action.playbackOptionError {
            errorBanner = message
            return
        }
        linkTask = Task {
            // A cancelled link may still be settling its authenticated switch.
            // Only the most recent link may proceed after that switch finishes.
            while switchingProfile {
                guard !Task.isCancelled, playbackScenes.accepts(scene) else { return }
                await withCheckedContinuation { profileSwitchWaiters.append($0) }
            }
            guard !Task.isCancelled, playbackScenes.accepts(scene) else { return }
            if let identifier = action.requestedProfile {
                do {
                    try await switchProfile(identifier: identifier, pin: nil)
                } catch {
                    guard !Task.isCancelled, playbackScenes.accepts(scene) else { return }
                    profiles = (try? engine.listProfiles()) ?? profiles
                    if case CinlumError.Auth = error,
                       let target = UserProfile.linkTarget(identifier, profiles: profiles), target.isPinProtected {
                        pendingLink = (target.id, action, scene)
                    } else {
                        errorBanner = error.userFacingMessage
                    }
                    showProfileSwitcher = true
                    return
                }
            }
            guard !Task.isCancelled else { return }
            await performLink(action, scene: scene)
        }
    }

    private func performLink(_ action: DeepLinkAction, scene: UUID?) async {
        guard playbackScenes.accepts(scene) else { return }
        switch action {
        case .open:
            await refreshAll()
        case .playItem(let serverId, let itemId, _):
            await launchPlayback(serverId: serverId, itemId: itemId, scene: scene)
        case .playByExternalId(let type, let tmdb, let tvdb, let imdb, let plex, _, _):
            let guid = plex.map { key in
                key.isEmpty || key.hasPrefix("plex://") ? key : "plex://\(type == .movie ? "movie" : "show")/\(key)"
            }
            await resolveLink(type: type, ids: ExternalIds(tmdb: tmdb, tvdb: tvdb, imdb: imdb, plexGuid: guid), scene: scene)
        case .tuneLiveChannel(let channel, let server, _, _):
            await openLiveChannel(channel, server: server, scene: scene)
        }
    }

    func openLiveChannel(_ channel: String, server: String?, scene: UUID?) async {
        guard !Task.isCancelled, let intent = reservePlayback(in: scene) else { return }
        selection = .liveTV
        let lineup = await refreshLiveTV()
        guard isCurrent(intent) else { return }
        if let match = LiveTvChannel.matching(channel, server: server, in: lineup, servers: servers) {
            await tune(match, scene: scene)
        } else if server.map({ failedLineupServers?.contains($0) ?? true }) ?? incompleteLineup {
            errorBanner = "The channel lookup was incomplete. Retry the link when the server is available."
        } else {
            errorBanner = "This live channel is unavailable on the requested server."
        }
    }

    func prepareRoomConnection(code: String?, relay: String?) throws -> UInt64? {
        guard !isConnectingRoom, watchTogetherState?.isConnected != true else { return nil }
        let request = try engine.wtPrepareRoom(roomCode: code, relayUrl: relay)
        pendingRoomRequest = request
        return request
    }

    func finishRoomConnection(_ request: UInt64) {
        if pendingRoomRequest == request { pendingRoomRequest = nil }
    }

    func startWatchTogetherPolling() {
        wtPollTask?.cancel()
        let revision = profileRevision
        wtPollTask = Task { [weak self] in
            var previous: RoomEpoch?
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(350)) } catch { return }
                guard let self, !Task.isCancelled, revision == self.profileRevision else { return }
                let events = self.engine.wtDrainEvents()
                for event in events where ["error", "warning", "closed"].contains(event.kind) {
                    let message = event.message ?? "The Watch Together room closed."
                    if self.activeVideoSession == nil { self.errorBanner = message } else { self.playerMessages.send(message) }
                }
                self.watchTogetherState = self.engine.wtState()
                guard self.remoteForeground, let room = self.watchTogetherState, room.isConnected else { continue }
                let epoch = RoomEpoch(room)
                defer { previous = epoch }
                guard self.activeVideoSession != nil else { continue }
                if let pending = self.pendingPublication {
                    if pending.epoch == epoch {
                        if pending.attempts > 0 { self.reconcileRoomPlayer(polling: true) }
                        continue
                    }
                    self.pendingPublication = nil
                }
                if self.isCurrentMedia(room) {
                    if self.matchedEpoch != epoch {
                        self.matchedEpoch = epoch
                        self.reconcileRoomPlayer()
                    }
                    self.sendRoomUpdate(room)
                } else if previous != epoch && !room.isHost && room.hasRoomMedia {
                    self.reportMismatch(epoch)
                }
            }
        }
    }

    func stopWatchTogetherPolling() {
        if roomLaunchID == launchID { launchID = UUID() }
        roomLaunchID = nil
        pendingPublication = nil
        pendingOffset = nil
        matchedEpoch = nil
        wtPollTask?.cancel()
        wtPollTask = nil
        watchTogetherState = nil
    }
}
