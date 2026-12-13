import Foundation

/// Capture progress ownership before starting asynchronous playback. Reports
/// from the retired player can finish after a successful profile switch.
struct PlaybackOwner: Equatable {
    let profileID: String
    let serverID: String
    let itemID: String
}

/// Preserve callback order even if the last periodic write is still in flight
/// when Stop retires this playback session.
@MainActor
final class PlaybackReporter {
    typealias Writer = (PlaybackOwner, Int64, Int64, String) async -> Void
    let owner: PlaybackOwner
    private let write: Writer
    private(set) var pending: Task<Void, Never>?

    init(owner: PlaybackOwner, write: @escaping Writer) {
        self.owner = owner
        self.write = write
    }

    convenience init(owner: PlaybackOwner, engine: CinlumEngine) {
        self.init(owner: owner) { owner, position, duration, state in
            try? await engine.reportProgressForProfile(profileId: owner.profileID, serverId: owner.serverID,
                itemId: owner.itemID, positionMs: position, durationMs: duration, state: state)
        }
    }

    func report(_ position: Int64, _ duration: Int64, _ state: String) {
        pending = Task { [pending, owner, write] in
            await pending?.value
            await write(owner, position, duration, state)
        }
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
    var plexDiscoverKey: String? {
        guard mediaType == .movie || mediaType == .show,
              let guid = externalIds.plexGuid,
              let url = URL(string: guid), url.scheme == "plex",
              url.host == (mediaType == .movie ? "movie" : "show"),
              url.pathComponents.count == 2, !url.lastPathComponent.isEmpty else { return nil }
        return url.lastPathComponent
    }
}
