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

extension LiveTvChannel {
    static func matching(_ channel: String, server: String?, in channels: [Self]) -> Self? {
        channels.first {
            (server == nil || $0.serverId == server) &&
            ($0.id == channel || $0.number == channel || $0.callSign.caseInsensitiveCompare(channel) == .orderedSame)
        }
    }

    func requiresPlexTune(provider: ServerType) -> Bool { provider == .plex }
}

extension DownloadItem {
    static func offlineSession(id: String, profile: String, rows: [Self],
                               readable: (URL) -> Bool) -> (Self, PlaybackSessionInfo)? {
        guard let row = rows.first(where: { $0.id == id && $0.profileId == profile && $0.status == .completed }),
              let path = row.localPath, !path.isEmpty else { return nil }
        let url = URL(fileURLWithPath: path)
        guard readable(url) else { return nil }
        return (row, PlaybackSessionInfo(streamUrl: url.absoluteString, hlsStreamUrl: nil,
            container: url.pathExtension, isDirectPlay: true, isOffline: true, headers: [],
            versionId: row.id, audioStreams: [], subtitleStreams: [], chapters: [], markers: [],
            resumePositionMs: 0, nextItem: nil, scrubBifUrl: nil))
    }
}

enum CompanionAction: Equatable {
    case toggle
    case seek(Int64)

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
