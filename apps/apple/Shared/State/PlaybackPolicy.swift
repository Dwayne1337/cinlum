import AudioToolbox
import Combine
import Foundation

/// The device format check narrows malformed pages down to individual items.
/// Stop retrying when even single-item requests repeatedly fail to parse.
struct FormatScan {
    static func summary(passed: Int, total: Int, unit: String) -> (status: String, log: String) {
        guard total > 0 else { return ("No \(unit) to run", "FAIL no \(unit) to run") }
        return ("Passed \(passed) of \(total) \(unit)", "complete \(passed)/\(total)")
    }

    private(set) var offset = 0
    private(set) var limit = 500
    private var total: Int?
    private var skipped = 0

    var hasMore: Bool { total.map { offset < $0 } ?? true }

    mutating func advance(count: Int, total: Int?) {
        self.total = count == 0 ? offset : total ?? self.total
        offset += count
        skipped = 0
        limit = 500
    }

    mutating func retryMalformedPage() throws {
        if limit > 1 {
            limit = max(1, limit / 10)
            return
        }
        guard skipped < 3 else { throw URLError(.cannotParseResponse) }
        skipped += 1
        offset += 1
        limit = 500
    }
}

/// Only count continuous buffering at the same playback position.
struct MpvStallMonitor {
    private var waiting: (position: Int64, since: ContinuousClock.Instant)?

    mutating func timedOut(position: Int64, buffering: Bool, playing: Bool, ended: Bool,
                           now: ContinuousClock.Instant = .now) -> Bool {
        guard buffering, playing, !ended else {
            waiting = nil
            return false
        }
        guard let waiting, waiting.position == position else {
            self.waiting = (position, now)
            return false
        }
        return waiting.since.duration(to: now) >= .seconds(25)
    }
}

struct PlaybackSleepTimer {
    // Zero denotes the end of this video. Expiry is independent of the
    // schedule so room updates stay suspended until explicit resume.
    var minutes: Int?
    var expired = false

    mutating func expire() {
        minutes = nil
        expired = true
    }

    mutating func expireAtEnd() -> Bool {
        guard minutes == 0 else { return false }
        expire()
        return true
    }
}

/// AVPlayer can be ready while the opening seek or track restoration is still in flight.
enum AVTransportIntent: Equatable {
    case waiting, pause, play(Float)

    init(opened: Bool, ready: Bool, seeking: Bool, playing: Bool, speed: Double) {
        guard opened, ready, !seeking else { self = .waiting; return }
        self = playing ? .play(Float(speed)) : .pause
    }
}

/// mpv can keep reporting EOF until an asynchronous seek takes effect.
/// During that interval Play must preserve the requested seek target.
enum PlaybackEndState {
    case active, ended, seekingFromEnd

    var needsRewind: Bool { self == .ended }

    mutating func seek(to position: Int64, duration: Int64, asynchronous: Bool) {
        guard self != .active, duration <= 0 || position < duration else { return }
        self = asynchronous ? .seekingFromEnd : .active
    }
}

/// Capture progress ownership before starting asynchronous playback. Reports
/// from the retired player can finish after a successful profile switch.
struct PlaybackOwner: Hashable {
    let profileID: String
    let serverID: String
    let itemID: String
    let provider: ProgressOwner?

    var verifiedProvider: ProgressOwner? {
        guard let provider, provider.profileId == profileID, provider.serverId == serverID else { return nil }
        return provider
    }
}

/// Video and music share an ordered writer. A new player can start while
/// the old player's last periodic write and Stop are still queued.
@MainActor
final class PlaybackReporter {
    private struct Session {
        weak var reporter: PlaybackReporter?
    }
    private static var sessions: [Session] = []
    private static var tail: Task<Void, Never>?
    private static var staging: Task<Void, Never>?
    // A Stop can still be waiting behind another provider call when a new
    // session opens. Keep its position through any overlapping preparation,
    // even if the write finishes before the resolved episode is known.
    fileprivate struct ResumePosition {
        let id: UUID
        let position: Int64
    }

    @MainActor
    final class ResumeRead {
        fileprivate var positions = [PlaybackOwner: [ResumePosition]]()

        func apply(to session: inout PlaybackSessionInfo, profile: String, server: String, item: String) {
            let key = PlaybackOwner(profileID: profile, serverID: server, itemID: item, provider: session.progressOwner)
            if let position = positions[key]?.last { session.resumePositionMs = position.position }
        }
    }

    private static let reads = NSHashTable<ResumeRead>.weakObjects()
    private static var queued = [PlaybackOwner: [ResumePosition]]()

    static func beginResumeRead() -> ResumeRead {
        let read = ResumeRead()
        read.positions = queued
        reads.add(read)
        return read
    }

    static func watchedChanged(provider: ProgressOwner, item: String) {
        let key = PlaybackOwner(profileID: provider.profileId, serverID: provider.serverId, itemID: item, provider: provider)
        // Only later callbacks remain queued. If their local writes fail,
        // overlapping preparations must fall back to the acknowledged reset.
        let reset = ResumePosition(id: UUID(), position: 0)
        let positions = [reset] + (queued[key] ?? [])
        for read in reads.allObjects { read.positions[key] = positions }
    }

    // A speculative write shadows the previous checkpoint only until SQLite
    // settles it. A later report may already be queued for the same owner.
    private static func resolvePosition(_ owner: PlaybackOwner, id: UUID, staged: Bool) {
        func resolve(_ positions: inout [PlaybackOwner: [ResumePosition]]) {
            guard let index = positions[owner]?.firstIndex(where: { $0.id == id }) else { return }
            if staged { positions[owner]?.removeFirst(index) }
            else { positions[owner]?.remove(at: index) }
            if positions[owner]?.isEmpty == true { positions[owner] = nil }
        }
        resolve(&queued)
        for read in reads.allObjects { resolve(&read.positions) }
    }

    // Activity reflects the transport, even for broadcasts and other
    // sessions without a progress owner. Never queue it behind a write.
    enum Activity { case playing, paused, stopped }
    typealias ActivityHandler = (Activity, Int64, Int64) -> Void
    var activity: ActivityHandler?

    private var superseded = false
    private(set) var hasStarted = false
    typealias Writer = (PlaybackOwner, Int64, Int64, String) async -> Void
    let owner: PlaybackOwner
    private enum Destination {
        case engine(CinlumEngine)
        case writer(Writer)
    }
    private let destination: Destination
    private(set) var pending: Task<Void, Never>?

    private init(owner: PlaybackOwner, destination: Destination) {
        self.owner = owner
        self.destination = destination
        Self.sessions.removeAll { $0.reporter == nil }
        Self.sessions.append(Session(reporter: self))
    }

    convenience init(owner: PlaybackOwner, write: @escaping Writer) {
        self.init(owner: owner, destination: .writer(write))
    }

    convenience init(owner: PlaybackOwner, engine: CinlumEngine) {
        self.init(owner: owner, destination: .engine(engine))
    }

    // Both kinds of report capture their SQLite state in submission order.
    // The local queue never waits for a provider response.
    static func stage(_ prepare: @escaping @Sendable () throws -> PlaybackReport) -> Task<Result<PlaybackReport, Error>, Never> {
        let prior = staging
        let staged = Task.detached {
            await prior?.value
            return Result { try prepare() }
        }
        staging = Task { _ = await staged.value }
        return staged
    }

    // Reserve the button press in the same order as player callbacks. A
    // delayed Stop must finish before the manual change reaches the server.
    static func enqueueWatchedChange(_ change: @escaping @MainActor () async -> Bool) -> Task<Bool, Never> {
        let previous = tail
        let result = Task {
            await previous?.value
            return await change()
        }
        tail = Task { _ = await result.value }
        return result
    }

    func finish() async {
        await pending?.value
    }

    func report(_ position: Int64, _ duration: Int64, _ state: String) {
        guard !superseded else { return }
        if state == "started" {
            guard !hasStarted else { return }
            hasStarted = true
        } else if state == "stopped" {
            hasStarted = false
        } else if duration <= 0 {
            return
        }
        guard let provider = owner.verifiedProvider else { return }
        if pending == nil {
            // A disappearing overlay can still call Stop after its replacement
            // has already reported. Only retire earlier sessions for this owner.
            for session in Self.sessions {
                guard let earlier = session.reporter else { continue }
                if earlier === self { break }
                if earlier.owner == owner { earlier.superseded = true }
            }
        }
        let id = UUID()
        if state != "started", duration > 0, position >= 0 {
            let resume = position >= duration ? 0 : position
            let entry = ResumePosition(id: id, position: resume)
            Self.queued[owner, default: []].append(entry)
            for read in Self.reads.allObjects { read.positions[owner, default: []].append(entry) }
        }
        // Serialize local writes independently of provider latency. SQLite
        // runs off the main actor and each delivery owns its exact report.
        let report: Task<Result<PlaybackReport, Error>, Never>?
        if case .engine(let engine) = destination {
            let item = owner.itemID
            report = Self.stage {
                try engine.stagePlaybackReport(owner: provider, itemId: item,
                    positionMs: position, durationMs: duration, state: state)
            }
        } else {
            report = nil
        }
        let previous = Self.tail
        let task = Task { [owner, destination] in
            let result = await report?.value
            if case .failure = result {
                Self.resolvePosition(owner, id: id, staged: false)
                await previous?.value
                return
            }
            Self.resolvePosition(owner, id: id, staged: true)
            await previous?.value
            switch destination {
            case .writer(let write):
                await write(owner, position, duration, state)
            case .engine(let engine):
                if case .success(let staged) = result {
                    try? await engine.deliverPlaybackReport(report: staged)
                }
            }
            Self.queued[owner]?.removeAll { $0.id == id }
            if Self.queued[owner]?.isEmpty == true { Self.queued[owner] = nil }
        }
        Self.tail = task
        pending = task
    }
}

/// Owned by one player. Once Plex accepts a download, retrying that key
/// only reads the edition, even if the search sheet was closed meanwhile.
@MainActor
final class SubtitleDownloads: ObservableObject {
    @Published private(set) var busy = false
    @Published private(set) var pendingKeys = Set<String>()
    @Published private(set) var message: String?

    struct Refresh {
        let streams: [MediaStream]
        let hasNewTracks: Bool
    }

    func fetch(_ key: String, item: MediaItem, edition: String, existing: [MediaStream], engine: CinlumEngine,
               isCurrent: () -> Bool) async -> Refresh? {
        guard !busy, isCurrent() else { return nil }
        busy = true
        message = nil
        defer { busy = false }
        do {
            if !pendingKeys.contains(key) {
                try await engine.downloadOnlineSubtitle(serverId: item.serverId, itemId: item.id, downloadKey: key)
                guard isCurrent() else { return nil }
                pendingKeys.insert(key)
            }
            let detail = try await engine.getMediaDetail(serverId: item.serverId, itemId: item.id)
            guard isCurrent() else { return nil }
            let streams = detail.versions.first { $0.id == edition }?.streams.filter { $0.kind == .subtitle }
            guard detail.item.scopedID == item.scopedID, let streams else {
                throw CinlumError.NotFound(message: "Subtitle tracks unavailable.")
            }
            // Plex stream IDs do not identify download keys. Even a single
            // addition may come from another client. Keep retries read-only.
            let previous = Set(existing.map(\.id))
            let added = streams.contains { !$0.id.isEmpty && !previous.contains($0.id) }
            message = added
                ? "New tracks are available. Choose one in Subtitles or retry if yours is missing."
                : "No new subtitle tracks found. Retry the refresh to check again."
            return Refresh(streams: streams, hasNewTracks: added)
        } catch {
            guard isCurrent() else { return nil }
            message = pendingKeys.contains(key)
                ? "Subtitle downloaded, but the track list could not be refreshed."
                : "The server could not download this subtitle."
            return nil
        }
    }
}

/// AVFoundation can reorder and omit streams on remux. Never infer identity
/// from the option's position in a group.
struct NativeTrack {
    let key: String
    let language: String?
    let forced: Bool

    static func selectionIndex(in ids: [String?], sessionID: String? = nil, savedID: String?) -> Int? {
        guard let desired = sessionID ?? savedID else { return nil }
        return ids.firstIndex(of: desired)
    }

    private static func code(_ language: String?) -> String? {
        guard let language, !language.isEmpty,
              let value = Locale.Language(identifier: language).languageCode?.identifier(.alpha3),
              value != "und" else { return nil }
        return value
    }

    static func identities(_ options: [Self], streams: [MediaStream]) -> [String?] {
        options.map { option in
            if let code = code(option.language),
               options.filter({ Self.code($0.language) == code && $0.forced == option.forced }).count == 1 {
                let matches = streams.filter {
                    !$0.isExternal && Self.code($0.languageCode) == code && $0.isForced == option.forced
                }
                if matches.count == 1, !matches[0].id.isEmpty { return matches[0].id }
            }
            guard !option.key.isEmpty, options.filter({ $0.key == option.key }).count == 1 else { return nil }
            return "av-option:" + option.key
        }
    }
}

extension DeepLinkAction {
    var playbackOptionError: String? {
        switch self {
        case .playByExternalId(_, _, _, _, _, let mode, _) where mode != "next":
            return "This playback mode is unsupported. Use mode=next."
        case .tuneLiveChannel(_, _, let start, _) where start != "live":
            return "Only the current broadcast is supported. Use start=live."
        default: return nil
        }
    }

    var requestedProfile: String? {
        switch self {
        case .open(let profile), .playItem(_, _, let profile),
             .playByExternalId(_, _, _, _, _, _, let profile),
             .tuneLiveChannel(_, _, _, let profile): return profile
        }
    }
}

extension UserProfile {
    static func linkTarget(_ identifier: String, profiles: [Self]) -> Self? {
        let local = profiles.filter { $0.plexHomeUuid == nil }
        return local.first { $0.id == identifier } ??
            local.first { $0.name.caseInsensitiveCompare(identifier) == .orderedSame }
    }
}

extension PlaybackDefaults {
    static let overlayZoomRange = 0.5...3.0

    static func zoomPercent(_ zoom: Double) -> Int {
        let bounded = zoom.isFinite ? min(3, max(0.5, zoom)) : 1
        return Int((bounded * 100).rounded())
    }
}

enum RequestSeasons {
    static func parse(_ text: String) -> [Int32]? {
        var seasons = [Int32]()
        for part in text.components(separatedBy: ",") {
            guard let season = Int32(part.trimmingCharacters(in: .whitespacesAndNewlines)), season >= 0 else { return nil }
            seasons.append(season)
        }
        return seasons
    }
}

extension MediaItem {
    var canMarkWatched: Bool { [.movie, .show, .season, .episode, .clip].contains(mediaType) }
    var canDownload: Bool { [.movie, .episode, .track, .album, .clip].contains(mediaType) }

    // A partially watched season can be completed or cleared. Some servers
    // omit the count, so keep both choices available in that case.
    var canMarkUnwatched: Bool {
        guard canMarkWatched else { return false }
        if isWatched || viewOffsetMs > 0 { return true }
        return (mediaType == .show || mediaType == .season) && viewedLeafCount != 0
    }

    func seasonEpisodes(in children: [MediaItem]) -> [MediaItem] {
        guard mediaType == .season else { return [] }
        var seen = Set<String>()
        return children.filter {
            $0.mediaType == .episode && $0.serverId == serverId && ($0.parentId == nil || $0.parentId == id)
                && seen.insert($0.id).inserted
        }
    }

    var plexDiscoverKey: String? {
        guard mediaType == .movie || mediaType == .show,
              let guid = externalIds.plexGuid,
              let url = URL(string: guid), url.scheme == "plex",
              url.host == (mediaType == .movie ? "movie" : "show"),
              url.pathComponents.count == 2, !url.lastPathComponent.isEmpty else { return nil }
        return url.lastPathComponent
    }
}

extension LiveTvChannel {
    static func matching(_ channel: String, server: String?, in channels: [Self], servers: [ServerConnection]) -> Self? {
        guard let match = channels.first(where: {
            (server == nil || $0.serverId == server) &&
            ($0.id == channel || $0.number == channel || $0.callSign.caseInsensitiveCompare(channel) == .orderedSame)
        }) else { return nil }
        guard match.dvrKey == nil, servers.first(where: { $0.id == match.serverId })?.serverType == .plex else {
            return match
        }
        // A Plex channel can appear in both a keyless lineup and a tunable one.
        return channels.first {
            $0.serverId == match.serverId && $0.id == match.id && $0.dvrKey != nil
        } ?? match
    }

    func requiresPlexTune(provider: ServerType) -> Bool { provider == .plex }
}

extension DownloadItem {
    var canPause: Bool { status == .downloading || status == .queued }
    var canResume: Bool { status == .paused || status == .failed }

    static func offlineSession(id: String, profile: String, rows: [Self],
                               resume: (ProgressOwner, String) -> Int64 = { _, _ in 0 },
                               readable: (URL) -> Bool) -> (Self, PlaybackSessionInfo)? {
        guard let row = rows.first(where: { $0.id == id && $0.profileId == profile && $0.status == .completed }),
              let path = row.localPath, !path.isEmpty else { return nil }
        let url = URL(fileURLWithPath: path)
        guard readable(url) else { return nil }
        let position = row.progressOwner.map { resume($0, row.itemId) } ?? 0
        return (row, PlaybackSessionInfo(streamUrl: url.absoluteString, hlsStreamUrl: nil,
            container: url.pathExtension, isDirectPlay: true, isOffline: true, headers: [],
            versionId: row.versionId ?? "offline", audioStreams: [], subtitleStreams: [], chapters: [], markers: [],
            resumePositionMs: position, nextItem: nil, scrubBifUrl: nil, progressOwner: row.progressOwner))
    }
}

extension PlaybackSessionInfo {
    /// Legacy downloads have no provider edition. Never share the local row ID.
    var shareableVersion: String? { isOffline && versionId == "offline" ? nil : versionId }
}

enum CompanionAction: Equatable {
    case toggle
    case seek(Int64)

    static func permitsTransport(in room: WatchTogetherRoomState?, matches: (WatchTogetherRoomState) -> Bool) -> Bool {
        guard let room, room.isConnected else { return true }
        return room.canControl && matches(room)
    }

    static func resolve(_ command: String, playing: Bool, position: Int64, duration: Int64) -> Self? {
        switch command {
        case "play" where !playing, "pause" where playing, "toggle": return .toggle
        case "seek_forward": return .seek(localTarget(position, offset: 10_000, duration: duration))
        case "seek_backward": return .seek(localTarget(position, offset: -10_000, duration: duration))
        default: return nil
        }
    }
}

func localTarget(_ position: Int64, offset: Int64, duration: Int64) -> Int64 {
    let (sum, overflow) = position.addingReportingOverflow(offset)
    let target = overflow ? (offset < 0 ? 0 : Int64.max) : max(0, sum)
    return duration > 0 ? min(target, duration) : target
}

extension ExternalIds {
    enum Match { case verified, conflict, unavailable }

    func compare(to other: Self) -> Match {
        let pairs = [(imdb, other.imdb), (tmdb, other.tmdb), (tvdb, other.tvdb), (plexGuid, other.plexGuid)]
        var result = Match.unavailable
        for (lhs, rhs) in pairs {
            guard let lhs, !lhs.isEmpty, let rhs, !rhs.isEmpty else { continue }
            if lhs != rhs { return .conflict }
            result = .verified
        }
        return result
    }
}

struct RoomEpoch: Equatable {
    let relay: String
    let code: String
    let peer: String
    let epoch: Int64
    let server: String?
    let item: String?
    let version: String?

    init(_ room: WatchTogetherRoomState) {
        relay = room.relayUrl
        code = room.roomCode
        peer = room.selfPeerId
        epoch = room.mediaEpoch
        server = room.cinlumServerId
        item = room.cinlumItemId
        version = room.cinlumVersionId
    }

    func isCurrent(_ room: WatchTogetherRoomState?) -> Bool {
        guard let room, room.isConnected else { return false }
        return self == RoomEpoch(room)
    }
}

struct RoomPublication {
    let epoch: RoomEpoch
    let video: UUID
    private(set) var attempts = 0

    var exhausted: Bool { attempts >= 4 }

    mutating func beginAttempt(room: WatchTogetherRoomState, currentVideo: UUID, polling: Bool) -> Bool {
        guard room.isHost, epoch.isCurrent(room), video == currentVideo, !exhausted,
              attempts == 0 || polling else { return false }
        attempts += 1
        return true
    }
}

enum RoomPlayerPhase: Equatable {
    case opening, ready, failed

    init(opened: Bool, buffering: Bool, failed: Bool) {
        self = failed ? .failed : (opened && !buffering ? .ready : .opening)
    }

    var status: (player: String, match: String) {
        switch self {
        case .opening: return ("idle", "matched")
        case .ready: return ("ready", "matched")
        case .failed: return ("idle", "unavailable")
        }
    }
}

/// Changing the room's media requires host authority even with shared transport.
enum VideoAuthority: Equatable {
    case personal, host(RoomEpoch), guest

    init(_ room: WatchTogetherRoomState?) {
        guard let room, room.isConnected else { self = .personal; return }
        self = room.isHost ? .host(RoomEpoch(room)) : .guest
    }

    var permitsAdvance: Bool { self != .guest }

    func permitsAutomaticSkip(matched: RoomEpoch?) -> Bool {
        switch self {
        case .personal: return true
        case .host(let epoch): return epoch == matched
        case .guest: return false
        }
    }
}

/// Local media stays controllable while an unrelated room is connected.
enum RoomTransport {
    case local, controller, follower

    init(_ room: WatchTogetherRoomState?, matches: (WatchTogetherRoomState) -> Bool) {
        guard let room, room.isConnected, matches(room) else { self = .local; return }
        self = room.canControl ? .controller : .follower
    }

    func followsUpdates(sleepExpired: Bool) -> Bool {
        self != .local && !sleepExpired
    }

    var permitsChanges: Bool { self != .follower }
}

struct RoomUpdate {
    let room: WatchTogetherRoomState
    var offsetChanged = false

    func seekTarget(position: Int64, duration: Int64) -> Int64? {
        let target = localTarget(room.positionMs, offset: room.localOffsetMs, duration: duration)
        return offsetChanged || abs(target - max(0, position)) > 1500 ? target : nil
    }
}

/// A local speed choice must not cancel the room's position and transport
/// refresh. The relay may still be acknowledging the new rate at readiness.
struct PendingRoomStart {
    let refresh: () -> RoomPlaybackStart?
    var selectedRate: Double?

    func resolve() -> RoomPlaybackStart? {
        guard var latest = refresh() else { return nil }
        if let selectedRate { latest.rate = selectedRate }
        return latest
    }
}

struct RoomPlaybackStart: Equatable {
    let position: Int64
    var rate: Double
    let playing: Bool

    init(_ room: WatchTogetherRoomState, duration: Int64) {
        position = localTarget(room.positionMs, offset: room.localOffsetMs, duration: duration)
        rate = room.playbackRate
        playing = room.isPlaying
    }
}

extension WatchTogetherRoomState {
    private var mediaTitle: String? {
        guard let title = currentTitle?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty else { return nil }
        return title
    }

    var mediaDisplayTitle: String { mediaTitle ?? "Untitled media" }

    var mediaSearchQuery: String? {
        if let mediaTitle { return mediaTitle }
        guard let imdb = currentExternalIds?.imdb, !imdb.isEmpty else { return nil }
        return imdb
    }

    var hasRoomMedia: Bool {
        (cinlumServerId != nil && cinlumItemId != nil) || mediaSearchQuery != nil
    }

    func matches(_ item: MediaItem, version: String? = nil, allowTitle: Bool = false) -> Bool {
        let ids = currentExternalIds?.compare(to: item.externalIds) ?? .unavailable
        guard ids != .conflict else { return false }
        let exact = cinlumServerId == item.serverId && cinlumItemId == item.id
        // Legacy rooms can omit kind. Numeric catalog IDs overlap between
        // movies and episodes, so require corroborating title and episode data.
        let legacy = currentKind == nil
        let episode = currentKind == "episode" || (legacy && (currentSeriesTitle != nil || currentSeason != nil || currentEpisode != nil))
        if legacy && !exact {
            guard let title = currentTitle, !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  item.title.caseInsensitiveCompare(title) == .orderedSame,
                  currentYear == nil || currentYear == item.year else { return false }
            if episode {
                guard let series = currentSeriesTitle, !series.isEmpty, currentSeason != nil, currentEpisode != nil else { return false }
            } else if item.mediaType != .movie { return false }
        }
        if currentKind == "movie", item.mediaType != .movie { return false }
        if episode {
            guard item.mediaType == .episode else { return false }
            // Download rows can omit series metadata. Known conflicts still disqualify an exact ID.
            if let series = currentSeriesTitle, (!exact || item.grandparentTitle != nil),
               item.grandparentTitle?.caseInsensitiveCompare(series) != .orderedSame { return false }
            if let season = currentSeason, (!exact || item.parentIndexNumber != nil), season != item.parentIndexNumber { return false }
            if let episode = currentEpisode, (!exact || item.indexNumber != nil), episode != item.indexNumber { return false }
        }
        if let year = currentYear, let local = item.year, year != local { return false }
        if exact {
            if let version, let expected = cinlumVersionId { return version == expected }
            return true
        }
        guard currentKind != "video" else { return false }
        if ids == .verified { return true }
        guard allowTitle, let title = currentTitle, !title.isEmpty,
              item.title.caseInsensitiveCompare(title) == .orderedSame else { return false }
        // A unique title alone cannot distinguish remakes. Exact copies
        // and corroborated external IDs have already matched above.
        if item.mediaType == .movie {
            guard let year = currentYear, year > 0 else { return false }
            return item.year == year
        }
        return currentKind != "episode" || (currentSeriesTitle != nil && currentSeason != nil && currentEpisode != nil)
    }

    func bestCopy(in candidates: [MediaItem]) -> MediaItem? {
        let verified = candidates.filter { matches($0) }
        if currentKind == nil && verified.count > 1 { return nil }
        if let first = verified.first { return first }
        let byTitle = candidates.filter { matches($0, allowTitle: true) }
        return byTitle.count == 1 ? byTitle[0] : nil
    }
}

extension AudioQualityPreset {
    /// The universal audio endpoint negotiates direct play or conversion.
    /// Preserve the provider's escaped source ID, query and proxy prefix.
    func musicURL(_ original: String, provider: ServerType, offline: Bool) -> String {
        guard !offline, provider == .jellyfin || provider == .emby, preferredBitRate > 0,
              var parts = URLComponents(string: original),
              parts.path.hasSuffix("/universal"), parts.path.contains("/Audio/") else { return original }
        var fields = parts.percentEncodedQueryItems ?? []
        let options = ["MaxStreamingBitrate", "TranscodingContainer", "TranscodingProtocol", "AudioCodec"]
        fields.removeAll { options.contains($0.name) }
        fields.append(URLQueryItem(name: "MaxStreamingBitrate", value: String(Int(preferredBitRate))))
        fields.append(URLQueryItem(name: "TranscodingContainer", value: "mp3"))
        fields.append(URLQueryItem(name: "TranscodingProtocol", value: "http"))
        fields.append(URLQueryItem(name: "AudioCodec", value: "mp3"))
        parts.percentEncodedQueryItems = fields
        return parts.string ?? original
    }

    var preferredBitRate: Double {
        switch self {
        case .original: return 0
        case .kbps320: return 320_000
        case .kbps192: return 192_000
        case .kbps128: return 128_000
        }
    }
}

/// Only the last absolute seek belongs to a pending load.
struct MpvStartupSeek {
    private var pending: [String]?

    mutating func deferIfLoading(_ args: [String], ready: Bool) -> Bool {
        guard !ready, args.first == "seek" else { return false }
        pending = args
        return true
    }

    mutating func take() -> [String]? {
        defer { pending = nil }
        return pending
    }
}

/// One instance per mpv handle. FILE_LOADED can precede renderer readiness.
final class MpvStartupSubtitle {
    typealias Submit = ([String], UInt64) -> Bool
    private struct Selection {
        let command: [String]
        let completion: (Bool) -> Void
    }

    private var loaded = false
    private var pending = [Selection]()
    private var replyID: UInt64 = 1 // 0 is untracked, 1 belongs to loadfile.
    private var inFlight: Selection?

    func select(_ command: [String], submit: Submit, completion: @escaping (Bool) -> Void) {
        // Only startup choices can be replaced without affecting the decoder.
        if !loaded { pending.removeAll() }
        pending.append(Selection(command: command, completion: completion))
        submitNext(submit)
    }

    func fileLoaded(submit: Submit) {
        loaded = true
        submitNext(submit)
    }

    private func submitNext(_ submit: Submit) {
        while loaded, inFlight == nil, !pending.isEmpty {
            let next = pending.removeFirst()
            replyID += 1
            inFlight = next
            if submit(next.command, replyID) { return }
            inFlight = nil
            next.completion(false)
        }
    }

    func finish(reply: UInt64, success: Bool, submit: Submit) {
        guard reply == replyID, let selection = inFlight else { return }
        inFlight = nil
        selection.completion(success)
        submitNext(submit)
    }
}

enum PlaybackOutput {
    // mpv also applies global headers to external subtitle requests. Plex
    // already authenticates the stream itself in its query string.
    static func mpvHeaders(_ headers: [KeyValue], stream: String) -> [KeyValue] {
        guard URLComponents(string: stream)?.queryItems?.contains(where: {
            $0.name.lowercased() == "x-plex-token" && $0.value?.isEmpty == false
        }) == true else { return headers }
        return headers.filter { $0.key.lowercased() != "x-plex-token" }
    }

    static func trackOptions(audio: [MediaStream], audioOnly: Bool, audioDelayMs: Int32) -> [String: String] {
        var options = ["audio-delay": String(Double(audioDelayMs) / 1000)]
        if audioOnly { options["vid"] = "no" }
        let embedded = audio.filter { !$0.isExternal }
        if let index = embedded.firstIndex(where: { $0.isSelected }) {
            options["aid"] = String(index + 1)
        }
        return options
    }

    static func liveMpvOptions(from old: AppSettings, to new: AppSettings, audioOnly: Bool) -> [String: String] {
        var options = [String: String]()
        if old.cacheAhead != new.cacheAhead {
            let seconds = cacheAheadSeconds(target: new.cacheAhead)
            #if os(iOS)
            options["cache"] = seconds == nil ? "auto" : "yes"
            #endif
            options["cache-secs"] = String(seconds ?? 3_600_000)
        }
        if old.audioChannelLimit != new.audioChannelLimit {
            options["audio-channels"] = new.audioChannelLimit == .stereo ? "stereo" :
                (new.audioChannelLimit == .surround51 ? "5.1" : "auto")
        }
        var boost = new.centerChannelBoost
        #if os(macOS)
        if old.audioPassthrough != new.audioPassthrough {
            options["audio-spdif"] = new.audioPassthrough ? "ac3,eac3,dts,dts-hd,truehd" : ""
        }
        boost = boost && !new.audioPassthrough
        #endif
        if old.audioChannelLimit != new.audioChannelLimit || old.centerChannelBoost != new.centerChannelBoost ||
            old.loudnessNormalization != new.loudnessNormalization || old.audioPassthrough != new.audioPassthrough {
            options["af"] = audioFilter(stereo: new.audioChannelLimit == .stereo, boost: boost,
                                        normalize: new.loudnessNormalization) ?? ""
        }
        guard !audioOnly else { return options }
        if old.hardwareDecoding != new.hardwareDecoding {
            options["hwdec"] = new.hardwareDecoding ? "videotoolbox" : "no"
        }
        if old.hdrEnabled != new.hdrEnabled {
            options.merge(videoOptions(hdr: new.hdrEnabled)) { _, value in value }
            if new.hdrEnabled {
                for key in ["target-prim", "target-trc", "target-peak"] { options[key] = "auto" }
            }
        }
        if old.subtitleFontSize != new.subtitleFontSize { options["sub-font-size"] = String(new.subtitleFontSize) }
        if old.subtitleColorHex != new.subtitleColorHex { options["sub-color"] = new.subtitleColorHex }
        if old.playbackDefaults.subtitlePosition != new.playbackDefaults.subtitlePosition {
            options["sub-pos"] = String(new.playbackDefaults.subtitlePosition)
        }
        return options
    }

    static func audioFilter(stereo: Bool, boost: Bool, normalize: Bool) -> String? {
        var filters = [String]()
        // Raise the center mix coefficient from -3 dB to unity before normalization.
        if stereo && boost { filters.append("aresample=ochl=stereo:clev=1") }
        if normalize { filters.append("loudnorm") }
        return filters.isEmpty ? nil : "lavfi=[" + filters.joined(separator: ",") + "]"
    }

    static func videoOptions(hdr: Bool) -> [String: String] {
        var options = ["tone-mapping": "bt.2446a", "hdr-compute-peak": hdr ? "auto" : "no"]
        if !hdr {
            options["target-prim"] = "bt.709"
            options["target-trc"] = "bt.1886"
            options["target-peak"] = "100"
        }
        return options
    }

    static func centerIndex(_ layout: AudioChannelLayoutTag) -> Int? {
        switch layout {
        case kAudioChannelLayoutTag_MPEG_5_1_A, kAudioChannelLayoutTag_MPEG_7_1_A,
             kAudioChannelLayoutTag_MPEG_7_1_C: return 2
        case kAudioChannelLayoutTag_MPEG_5_1_B: return 4
        case kAudioChannelLayoutTag_MPEG_5_1_C, kAudioChannelLayoutTag_EAC3_7_1_A: return 1
        case kAudioChannelLayoutTag_MPEG_5_1_D, kAudioChannelLayoutTag_MPEG_7_1_B,
             kAudioChannelLayoutTag_AAC_7_1_B, kAudioChannelLayoutTag_AAC_7_1_C: return 0
        default: return nil
        }
    }

    static func boostCenter(_ samples: UnsafeMutableBufferPointer<Float>, center: Int, stride: Int) {
        guard center >= 0, center < stride else { return }
        var index = center
        while index < samples.count {
            samples[index] = min(1, max(-1, samples[index] * 1.41421356))
            index += stride
        }
    }
}

enum AppleShaders {
    // The bundled NVScaler uses SDR luma thresholds before output tone mapping.
    static func mobilePreset(_ preset: String, inputGamma: String?) -> String {
        guard preset == "nvscaler" else { return preset }
        switch inputGamma {
        case "bt.1886", "bt.709", "srgb", "gamma1.8", "gamma2.0", "gamma2.2", "gamma2.4", "gamma2.6", "gamma2.8":
            return preset
        default: return "none"
        }
    }

    static func resources(for preset: String, compute: Bool) -> [String]? {
        switch preset {
        case "none", "": return []
        case "anime4k_fast", "anime4k_hq":
            let size = preset == "anime4k_fast" ? "M" : "VL"
            return ["anime4k/Anime4K_Compute_Statistics.glsl", "anime4k/Anime4K_Restore_CNN_\(size).glsl",
                    "anime4k/Anime4K_Upscale_CNN_x2_\(size).glsl", "anime4k/Anime4K_Clamp_Highlights.glsl"]
        case "artcnn": return ["artcnn/ArtCNN_C4F16.glsl"]
        case "nvscaler" where compute: return ["nvscaler/NVScaler.glsl"]
        default: return nil
        }
    }

    static func paths(for preset: String, compute: Bool,
                      root: URL? = Bundle.main.resourceURL?.appendingPathComponent("shaders"),
                      output: URL = .temporaryDirectory) -> String? {
        guard let files = resources(for: preset, compute: compute) else { return nil }
        guard !files.isEmpty else { return "" }
        guard let root else { return nil }
        let urls = files.map { root.appendingPathComponent($0) }
        guard urls.allSatisfy({ FileManager.default.isReadableFile(atPath: $0.path) }) else { return nil }
        // gpu-next scopes saved textures to one shader. Keep the original
        // statistics and their final clamp together across the CNN passes.
        if compute && files.count > 1 {
            let shader = output.appendingPathComponent("\(preset).glsl")
            do {
                var source = Data()
                for url in urls {
                    source.append(try Data(contentsOf: url))
                    source.append(0x0A)
                }
                try source.write(to: shader, options: .atomic)
                return shader.path
            } catch { return nil }
        }
        return urls.map(\.path).joined(separator: ":")
    }
}
