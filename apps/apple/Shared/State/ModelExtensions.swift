import Foundation

extension MediaItem: Identifiable {}

// The same track or video may appear at several positions in one playlist.
struct DetailEntry: Identifiable {
    struct ID: Hashable {
        let position: Int
        let server: String
        let item: String
    }

    let position: Int
    let item: MediaItem
    var id: ID { ID(position: position, server: item.serverId, item: item.id) }
}

extension Array where Element == Hub {
    // Use one title per visible shelf first, then fill any remaining slots in shelf order.
    var spotlightItems: [MediaItem] {
        let rows = map { hub in
            hub.items.filter { $0.mediaType == .movie || $0.mediaType == .show || $0.mediaType == .episode }
        }
        var seen = Set<String>()
        var result: [MediaItem] = []
        for row in [rows.compactMap(\.first)] + rows {
            for item in row where seen.insert(item.scopedID).inserted {
                result.append(item)
                if result.count == 5 { return result }
            }
        }
        return result
    }
}

extension Array where Element == MediaItem {
    mutating func updateWatched(_ updated: MediaItem) {
        for index in indices where self[index].serverId == updated.serverId && self[index].id == updated.id {
            self[index].isWatched = updated.isWatched
        }
    }
}

extension SearchResults {
    // A name can recur across servers. Keep the first credit for the detail lookup.
    var uniquePeople: [PersonCredit] {
        var seen = Set<String>()
        return people.filter { seen.insert($0.name).inserted }
    }

    mutating func updateWatched(_ updated: MediaItem) {
        movies.updateWatched(updated)
        shows.updateWatched(updated)
        episodes.updateWatched(updated)
        music.updateWatched(updated)
    }
}

enum WatchlistAction: Equatable {
    case add, remove, refresh

    init(feed: ExploreResult?, key: String) {
        guard let saved = feed?.isSavedOnPlex(key) else {
            self = .refresh
            return
        }
        self = saved ? .remove : .add
    }
}

extension ExploreResult {
    var suggestionRows: [CatalogRow] {
        rows.filter { $0.id != "plex-watchlist" && !$0.items.isEmpty }
    }

    var suggestionsFailed: Bool {
        failedRowIds.contains { $0 != "plex-watchlist" }
    }

    // Successful empty feeds omit their row. A failed lookup has unknown membership.
    func isSavedOnPlex(_ key: String) -> Bool? {
        guard !failedRowIds.contains("plex-watchlist") else { return nil }
        return rows.first { $0.id == "plex-watchlist" }?.items.contains { $0.id == key } ?? false
    }
}

struct CatalogCard: Identifiable {
    struct ID: Hashable {
        let source: CatalogSource
        let type: MediaType
        let providerID: String
    }

    let item: CatalogItem
    var id: ID { ID(source: item.source, type: item.mediaType, providerID: item.id) }
}
extension CatalogItem {
    var requestTMDBID: Int64? {
        if let value = externalIds.tmdb.flatMap(Int64.init), value > 0 { return value }
        guard source == .seerr, let fallback = Int64(id), fallback > 0 else { return nil }
        return fallback
    }
}

extension AdminDashboardSnapshot {
    var canEditLibraryAccess: Bool { shareableSectionsLoaded && sharedServersLoaded }
}

extension UserProfile: Identifiable {}
extension ServerConnection: Identifiable {}
extension LibrarySection: Identifiable {}
extension DownloadItem: Identifiable {}
extension SyncRule: Identifiable {}
extension LiveTvChannel: Identifiable {}
extension DvrRecording: Identifiable {}

// UniFFI's generated LocalizedError renders an enum debug description.
extension Error {
    var userFacingMessage: String {
        guard let error = self as? CinlumError else { return localizedDescription }
        switch error {
        case .ManagedUserCreated(let id, let message): return "Plex created profile \(id). \(message)"
        case .ManagedUserCreationUncertain(let message), .WatchedChangeAccepted(let message),
             .Network(let message), .Auth(let message), .NotFound(let message),
             .Storage(let message), .InvalidInput(let message), .Protocol(let message), .Internal(let message):
            return message
        }
    }
}

extension MediaItem {
    var scopedID: String { "\(serverId)::\(id)" }

    var episodeNumber: String? {
        guard mediaType == .episode else { return nil }
        let season = parentIndexNumber.map { String(format: "S%02d", $0) }
        let episode = indexNumber.map { String(format: "E%02d", $0) }
        let parts = [season, episode].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    var episodeContext: String? {
        guard mediaType == .episode else { return nil }
        let parts = [grandparentTitle, episodeNumber].compactMap { $0 }.filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}
extension LibrarySection {
    var scopedID: String { "\(serverId)::\(id)" }

    func shuffledItem(in folder: String?, engine: CinlumEngine) async throws -> MediaItem? {
        if let folder {
            return try await engine.shuffleLibraryFolder(serverId: serverId, libraryId: id, folderId: folder).first
        }
        return try await engine.shuffleLibrary(serverId: serverId, libraryId: id).first
    }
}

extension ServerCopyRef {
    var scopedID: String { "\(serverId)::\(itemId)" }
}

extension Hub {
    var isHomeSection: Bool {
        let key = hubKey.lowercased()
        return key == "continue_watching" || key == "next_up" || key.hasPrefix("nextup:")
            || key.hasPrefix("recent_library:") || key.hasPrefix("recent_") || key.hasPrefix("recentlyadded")
    }
}

extension LiveTvChannel {
    var scopedID: [String] { [serverId, lineupId ?? "", dvrKey.map(String.init) ?? "", id] }
}

/// Keep only coverage (including successful empty scopes) while older
/// refreshes are outstanding. A missing result failed for every server.
struct LiveTVCoverage {
    let lineup: LiveTvLineup?
    let failedSchedules: Set<String>?

    init(_ lineup: LiveTvLineup?, _ schedule: DvrSchedule?) {
        var coverage = lineup
        coverage?.channels = []
        self.lineup = coverage
        failedSchedules = schedule.map { Set($0.failedServerIds) }
    }
}

extension LiveTvLineup {
    private func failed(_ row: LiveTvChannel) -> Bool {
        guard let keys = failedDvrKeys[row.serverId] else { return failedServerIds.contains(row.serverId) }
        if let lineup = row.lineupId {
            return failedTuners.contains {
                $0.serverId == row.serverId && $0.lineupId == lineup && $0.dvrKey == row.dvrKey
            }
        }
        return row.dvrKey.map(keys.contains) ?? false
    }

    func retainingFailedChannels(from cached: [LiveTvChannel], newer: [LiveTVCoverage] = []) -> [LiveTvChannel] {
        func superseded(_ row: LiveTvChannel) -> Bool {
            newer.contains { $0.lineup?.failed(row) == false }
        }
        return channels.filter { !superseded($0) } + cached.filter { failed($0) || superseded($0) }
    }
}

extension DvrRecording {
    var scopedID: [String] { [serverId, id] }
}

extension LibraryPage {
    /// Offset belongs to the provider's page, including duplicate rows.
    func nextOffset(after offset: Int32) -> Int32? {
        guard !items.isEmpty, let end = Int32(exactly: Int(offset) + items.count), end > offset else { return nil }
        // Some providers cap every page below the requested size.
        let more = totalCount.map { end < $0 } ?? true
        return more ? end : nil
    }
}

extension Array where Element == String {
    /// Keep unavailable servers and other sidebar groups in their original slots.
    func replacingOrder(of visible: [String], with reordered: [String]) -> [String] {
        let included = Set(visible)
        guard included.count == reordered.count, included == Set(reordered) else { return self }
        var rest = reordered.makeIterator()
        var seen = Set<String>()
        var result = compactMap { key -> String? in
            guard included.contains(key) else { return key }
            return seen.insert(key).inserted ? rest.next() : nil
        }
        result.append(contentsOf: rest)
        return result
    }

    /// Keep unavailable IDs in their slots and add newly discovered rows in display order.
    func swapping(_ first: String, with second: String, visible: [String]) -> [String] {
        var known = Set(self)
        var order = self + visible.filter { known.insert($0).inserted }
        guard let a = order.firstIndex(of: first), let b = order.firstIndex(of: second) else { return self }
        order.swapAt(a, b)
        return order
    }
}

extension MetadataEditFields {
    static func changes(to item: MediaItem, title: String, summary: String, tagline: String, year: String) throws -> Self? {
        let parsed = try MetadataEditPayload.editedYear(year, previous: item.year)
        let fields = Self(title: title == item.title ? nil : title, sortTitle: nil,
                          summary: summary == (item.summary ?? "") ? nil : summary,
                          tagline: tagline == (item.tagline ?? "") ? nil : tagline,
                          year: parsed == item.year ? nil : parsed, contentRating: nil, genres: nil)
        guard fields.title != nil || fields.summary != nil || fields.tagline != nil || fields.year != nil else { return nil }
        return fields
    }
}

extension MetadataEditPayload {
    static func editedYear(_ input: String, previous: Int32?) throws -> Int32? {
        let value = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.isEmpty {
            guard previous == nil else { throw CinlumError.InvalidInput(message: "Plex requires a replacement year.") }
            return nil
        }
        guard let year = Int32(value), year > 0 else { throw CinlumError.InvalidInput(message: "Enter a valid year.") }
        return year
    }
}

extension AppSettings {
    func sameSeerrConfiguration(as other: Self) -> Bool {
        seerrAddress.utf8.elementsEqual(other.seerrAddress.utf8) &&
            (seerrApiKey ?? "").utf8.elementsEqual((other.seerrApiKey ?? "").utf8) &&
            allowsSeerrHTTP == other.allowsSeerrHTTP
    }

    var seerrAddress: String {
        get { seerrUrl ?? "" }
        set {
            if !newValue.utf8.elementsEqual(seerrAddress.utf8) { seerrHttpAllowedUrl = nil }
            seerrUrl = newValue.isEmpty ? nil : newValue
        }
    }

    var seerrHTTPAddress: String? {
        let address = seerrAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URLComponents(string: address), url.scheme?.lowercased() == "http",
              let host = url.host, !host.isEmpty, url.user == nil, url.password == nil,
              url.query == nil, url.fragment == nil else { return nil }
        return address
    }

    var allowsSeerrHTTP: Bool {
        get {
            guard let allowed = seerrHttpAllowedUrl, let address = seerrHTTPAddress else { return false }
            return allowed.utf8.elementsEqual(address.utf8)
        }
        set { seerrHttpAllowedUrl = newValue ? seerrHTTPAddress : nil }
    }
}

extension PlaybackDefaults {
    var speedOptions: [Double] {
        let presets = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2.0]
        return presets.contains(speed) ? presets : (presets + [speed]).sorted()
    }
}

struct SeerrTarget: Hashable {
    struct Reservation: Hashable {
        let address: String
        let apiKey: String
        let type: MediaType
        let tmdb: Int64
    }

    let profile: String
    let reservation: Reservation

    init(profile: String, settings: AppSettings, type: MediaType, tmdb: Int64) {
        self.profile = profile
        // Match the request URL construction without changing the saved
        // address used for configuration and explicit HTTP consent checks.
        var base = settings.seerrAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        while base.last == "/" { base.removeLast() }
        if var url = URLComponents(string: base), let scheme = url.scheme?.lowercased(),
           let host = url.host, !host.isEmpty {
            url.scheme = scheme
            url.host = host.lowercased()
            if (scheme == "https" && url.port == 443) || (scheme == "http" && url.port == 80) {
                url.port = nil
            }
            base = url.string ?? base
        }
        reservation = Reservation(address: base, apiKey: settings.seerrApiKey ?? "", type: type, tmdb: tmdb)
    }
}

/// Capture the confirmation before scheduling work. The core compares these
/// settings with the stored configuration for this profile before dispatch.
struct ConfirmedSeerrRequest {
    let target: SeerrTarget
    let settings: AppSettings
    let is4k: Bool
    let seasons: [Int32]

    func send(using engine: CinlumEngine) async throws {
        let payload = SeerrRequestPayload(tmdbId: target.reservation.tmdb, mediaType: target.reservation.type,
            is4k: is4k, seasons: seasons, serverId: nil, profileId: nil, rootFolder: nil)
        try await engine.requestOnSeerrIfCurrent(profileId: target.profile, payload: payload, expected: settings)
    }
}

struct RecordingSchedule {
    private(set) var recordings: [DvrRecording] = []
    private(set) var staleServers = Set<String>()
    private(set) var failed = false
    private(set) var loaded = false

    private var unavailable = false

    mutating func apply(_ result: DvrSchedule?, newer: [LiveTVCoverage] = []) {
        loaded = true
        if newer.isEmpty {
            unavailable = result == nil
            staleServers = Set(result?.failedServerIds ?? [])
            failed = unavailable || !staleServers.isEmpty
        }
        if let result {
            func superseded(_ row: DvrRecording) -> Bool {
                newer.contains { $0.failedSchedules?.contains(row.serverId) == false }
            }
            recordings = result.recordings.filter { !superseded($0) } + recordings.filter {
                result.failedServerIds.contains($0.serverId) || superseded($0)
            }
        }
        if unavailable { staleServers = Set(recordings.map(\.serverId)) }
    }
}

// Traverse once. A lazy collection may re-evaluate a filtering predicate
// while computing its indices, so a stateful filter cannot safely use prefix.
func uniqueSearchSuggestions(from items: some Sequence<MediaItem>) -> [MediaItem] {
    var seen = Set<String>()
    var result = [MediaItem]()
    for item in items where seen.insert(item.scopedID).inserted {
        result.append(item)
        if result.count == 24 { break }
    }
    return result
}
