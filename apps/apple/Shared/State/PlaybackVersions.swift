import Foundation

struct CopyLookup {
    var details = [MediaDetail]()
    var failed = Set<String>()
    var authoritative = true
}

/// Each read gets an order, but only a successful response supersedes an
/// earlier read for the same copy. Failed refreshes leave the fallback intact.
struct DetailSources {
    private(set) var values = [MediaDetail]()
    private var sequence = 0
    private var published = [String: Int]()
    private var latestListing = 0
    private var listed = Set<String>()
    private struct WatchKey: Hashable {
        let server: String
        let item: String

        init(_ value: MediaItem) {
            server = value.serverId
            item = value.id
        }
    }

    private var acknowledged = [WatchKey: (sequence: Int, watched: Bool)]()

    // Include preview-only pages and copies whose original read is still in flight.
    mutating func acknowledgeWatchChange(_ item: MediaItem) {
        acknowledgeWatched(!item.isWatched, for: item)
    }

    mutating func acknowledgeWatched(_ watched: Bool, for item: MediaItem) {
        acknowledged[WatchKey(item)] = (sequence, watched)
    }

    func displayedItem(_ item: MediaItem) -> MediaItem {
        guard let change = acknowledged[WatchKey(item)] else { return item }
        var updated = item
        updated.isWatched = change.watched
        return updated
    }

    func displayedItems(_ items: [MediaItem]) -> [MediaItem] {
        acknowledged.isEmpty ? items : items.map(displayedItem)
    }

    func nextEpisode(in children: [MediaItem]) -> MediaItem? {
        let episodes = displayedItems(children)
        return episodes.first { !$0.isWatched } ?? episodes.first
    }

    mutating func begin() -> Int {
        sequence += 1
        return sequence
    }

    private mutating func reconcileWatch(for item: MediaItem, request: Int) {
        let key = WatchKey(item)
        if let change = acknowledged[key], request > change.sequence {
            acknowledged.removeValue(forKey: key)
        }
    }

    mutating func publish(_ detail: MediaDetail, request: Int) {
        let key = detail.item.scopedID
        guard request >= latestListing || listed.contains(key) else { return }
        guard published[key, default: 0] <= request else { return }
        published[key] = request
        if !acknowledged.isEmpty {
            reconcileWatch(for: detail.item, request: request)
            for items in [detail.children, detail.extras, detail.related] {
                for item in items {
                    if acknowledged.isEmpty { break }
                    reconcileWatch(for: item, request: request)
                }
            }
        }
        if let index = values.firstIndex(where: { $0.item.scopedID == key }) {
            values[index] = detail
        } else {
            values.append(detail)
        }
    }

    mutating func replaceCopies(_ copies: CopyLookup, primary: String, request: Int) {
        if copies.authoritative && request >= latestListing {
            let present = copies.failed.union(copies.details.map { $0.item.scopedID })
            // A late first read may refer to a copy we have never published.
            latestListing = request
            listed = present.union([primary])
            // Advance previous removals too. An older replacement may still
            // be reading a copy that two consecutive listings both omitted.
            let removed = Set(published.compactMap { key, order in
                key != primary && !present.contains(key) && order <= request ? key : nil
            })
            for key in removed { published[key] = request }
            values.removeAll { removed.contains($0.item.scopedID) }
        }
        for copy in copies.details { publish(copy, request: request) }
    }
}

/// A version ID is only meaningful within the server and item that supplied it.
struct PlaybackVersion: Identifiable {
    struct ID: Hashable {
        let server: String
        let item: String
        let version: String
    }

    let detail: MediaDetail
    let version: MediaVersion

    var id: ID {
        ID(server: detail.item.serverId, item: detail.item.id, version: version.id)
    }

    private var resolutionRank: Int {
        switch version.videoResolution?.lowercased() {
        case "8k": return 4320
        case "4k", "uhd": return 2160
        case let value?: return Int(value.trimmingCharacters(in: CharacterSet(charactersIn: "pi"))) ?? 0
        case nil: return 0
        }
    }

    var resolution: String? {
        if version.videoResolution?.lowercased().hasSuffix("i") == true { return version.videoResolution }
        switch resolutionRank {
        case 4320: return "8K"
        case 2160: return "4K"
        case 0: return version.videoResolution
        default: return "\(resolutionRank)p"
        }
    }

    var badges: MediaBadges {
        var badges = detail.item.badges
        // Plex's item badges describe the first file only.
        if detail.versions.first?.id != version.id {
            badges.isHdr = false
            badges.isDolbyVision = false
            badges.isAtmos = false
            badges.audioChannels = nil
            badges.audioCodec = nil
            badges.resolution = nil
        }
        badges.resolution = resolution ?? badges.resolution
        badges.audioCodec = version.audioCodec ?? badges.audioCodec
        if let channels = version.audioChannels {
            badges.audioChannels = channels == 8 ? "7.1" : channels == 6 ? "5.1" : "\(channels).0"
        }
        return badges
    }

    static func choices(for details: [MediaDetail]) -> [PlaybackVersion] {
        details.flatMap { detail in
            detail.versions.map { PlaybackVersion(detail: detail, version: $0) }
        }.sorted { $0.resolutionRank > $1.resolutionRank }
    }

    static func copyReferences(item: MediaItem, preview: MediaItem?, matches: [MediaItem]) -> [ServerCopyRef] {
        var refs = item.alternateCopies + (preview?.alternateCopies ?? [])
        for match in matches {
            refs.append(ServerCopyRef(libraryTitle: match.libraryTitle, serverId: match.serverId,
                serverName: match.serverName, itemId: match.id, resolution: match.badges.resolution))
            refs += match.alternateCopies
        }
        var seen = Set([item.scopedID])
        return refs.filter { seen.insert($0.scopedID).inserted }
    }

    /// Home can include a subset of the copies found across libraries.
    static func otherCopies(of item: MediaItem, preview: MediaItem?, engine: CinlumEngine) async -> CopyLookup {
        guard item.mediaType == .movie else { return CopyLookup() }
        let lookup = try? await engine.lookupMediaCopies(item: item)
        let refs = copyReferences(item: item, preview: preview, matches: lookup?.matches ?? [])
        return await withTaskGroup(of: (Int, MediaDetail?).self) { group in
            for (index, ref) in refs.enumerated() {
                guard !Task.isCancelled else { break }
                group.addTask {
                    guard var detail = try? await engine.getMediaDetail(serverId: ref.serverId, itemId: ref.itemId),
                          detail.item.scopedID == ref.scopedID else { return (index, nil) }
                    if detail.item.libraryTitle == nil { detail.item.libraryTitle = ref.libraryTitle }
                    return (index, detail)
                }
            }
            var results = [(Int, MediaDetail)]()
            for await (index, detail) in group {
                if let detail { results.append((index, detail)) }
            }
            let details = results.sorted { $0.0 < $1.0 }.map(\.1)
            let failed = Set(refs.map(\.scopedID)).subtracting(details.map { $0.item.scopedID })
            return CopyLookup(details: details, failed: failed, authoritative: lookup?.complete == true)
        }
    }
}
