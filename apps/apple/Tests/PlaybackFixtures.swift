import Foundation

enum PlaybackFixtures {
    @MainActor
    static func run() async throws {
        precondition(RequestSeasons.parse("1, 2") == [1, 2])
        for invalid in ["", "1,x", "1,", "-1", "2147483648"] {
            precondition(RequestSeasons.parse(invalid) == nil)
        }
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
