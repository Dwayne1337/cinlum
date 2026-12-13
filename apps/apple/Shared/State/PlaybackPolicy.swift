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
