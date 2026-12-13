import Foundation

enum PlaybackFixtures {
    @MainActor
    static func run() async throws {
        precondition(RequestSeasons.parse("1, 2") == [1, 2])
        for invalid in ["", "1,x", "1,", "-1", "2147483648"] {
            precondition(RequestSeasons.parse(invalid) == nil)
        }
        let channels = ["A", "B"].map {
            LiveTvChannel(id: "same", serverId: $0, serverName: $0, number: "1", callSign: "ABC",
                          name: "One", thumbUrl: nil, isFavorite: false, currentProgram: nil)
        }
        precondition(channels[0].requiresPlexTune(provider: .plex))
        precondition(!channels[1].requiresPlexTune(provider: .jellyfin))
        precondition(LiveTvChannel.matching("1", server: "B", in: channels) == channels[1])
        precondition(LiveTvChannel.matching("abc", server: nil, in: channels) == channels[0])
        precondition(LiveTvChannel.matching("same", server: "C", in: channels) == nil)
        let downloads = ["HD", "UHD"].map {
            DownloadItem(id: $0, serverId: "A", itemId: "1", title: "Movie", subtitle: nil, mediaType: .movie,
                thumbUrl: nil, status: .completed, progress: 1, downloadedBytes: 100, totalBytes: 100,
                localPath: "/Media/My \($0).mp4", errorMessage: nil, profileId: "A")
        }
        let offline = DownloadItem.offlineSession(id: "UHD", profile: "A", rows: downloads) { _ in true }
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
        var profile = "A"
        let owner = PlaybackOwner(profileID: profile, serverID: "shared", itemID: "track")
        var reports: [(PlaybackOwner, Int64, String)] = []
        let reporter = PlaybackReporter(owner: owner) { source, position, _, state in
            await Task.yield()
            reports.append((source, position, state))
        }
        reporter.report(10, 100, "playing")
        profile = "B"
        reporter.report(20, 100, "stopped")
        await reporter.pending?.value
        precondition(reports.map { $0.0 } == [owner, owner] && owner.profileID != profile)
        precondition(reports.map { $0.1 } == [10, 20] && reports.last?.2 == "stopped")

        func chapter(_ title: String, _ start: Int64, _ end: Int64) -> Chapter {
            Chapter(id: title, title: title, startMs: start, endMs: end, thumbUrl: nil)
        }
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
