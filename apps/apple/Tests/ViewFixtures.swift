import AppKit
import SwiftUI

@MainActor
enum ViewFixtures {
    static func checkDetails(_ source: MediaDetail) {
        checkDetailBanner()
        checkSeasonSelection(source.item)
        checkEpisodeParents(source.item)
        precondition(DetailSynopsis.preview("Eine kurze Beschreibung.") == nil)
        precondition(DetailSynopsis.preview("Er kommt. Sie geht!   ") == nil)
        precondition(DetailSynopsis.preview("Er kommt. Sie geht! Was nun?") == "Er kommt. Sie geht!")
        precondition(DetailSynopsis.preview("One? Two.\nThree.") == "One? Two.")
        let primary = source.item
        var copy = source
        copy.item.serverId = "other"
        var details = DetailSources()
        let request = details.begin()
        details.publish(source, request: request)
        details.publish(copy, request: request)
        let selected = PlaybackVersion.choices(for: [copy]).first!.id
        func target(_ id: PlaybackVersion.ID?, preview: MediaItem? = nil) -> MediaItem? {
            details.metadataTarget(selectedID: id, server: primary.serverId, item: primary.id, preview: preview)
        }
        precondition(target(selected) == copy.item && target(nil) == primary)
        copy.versions = []
        copy.item.title = "Updated copy"
        let refresh = details.begin()
        details.publish(copy, request: refresh)
        precondition(target(selected, preview: primary) == copy.item)
        let missing = PlaybackVersion.ID(server: selected.server, item: "missing", version: selected.version)
        precondition(target(missing, preview: copy.item) == nil)
        details = DetailSources()
        precondition(target(selected, preview: primary) == nil && target(selected, preview: copy.item) == copy.item)
        precondition(target(nil, preview: copy.item) == nil && target(nil, preview: primary) == primary)

        var first = primary
        first.mediaType = .episode
        first.isWatched = false
        var second = first
        second.id = "second"
        var other = first
        other.serverId = "other"
        let episodes = [first, second]
        var watched = first
        watched.isWatched = true
        details.acknowledgeWatched(watched.isWatched, for: watched)
        precondition(details.displayedItems(episodes) == [watched, second])
        precondition(details.displayedItems([first, other, first]) == [watched, other, watched])
        precondition(details.nextEpisode(in: episodes) == second)
        details.acknowledgeWatched(true, for: second)
        precondition(details.nextEpisode(in: episodes) == watched)
        details.acknowledgeWatched(false, for: first)
        precondition(details.nextEpisode(in: [watched, second]) == first)
        precondition(details.nextEpisode(in: []) == nil)
    }

    private static func checkSeasonSelection(_ item: MediaItem) {
        var specials = item
        specials.mediaType = .season
        specials.id = "extras"
        specials.indexNumber = 0
        specials.isWatched = false
        var first = specials
        first.id = "one"
        first.indexNumber = 1
        first.isWatched = true
        var second = specials
        second.id = "two"
        second.indexNumber = 2
        let all = [specials, first, second]
        precondition(DetailSources.preferredSeason(in: all, requested: nil) == second)
        precondition(DetailSources.preferredSeason(in: all, requested: first.id) == first)
        precondition(DetailSources.preferredSeason(in: all, requested: specials.id) == specials)
        precondition(DetailSources.preferredSeason(in: [specials, first], requested: "missing") == first)
        precondition(DetailSources.preferredSeason(in: [], requested: nil) == nil)
    }

    private static func checkDetailBanner() {
        // A correct aspect ratio alone won't catch a title or a heavy fade
        // hiding the lower third. Check the rendered result as well.
        func check(width: CGFloat, limit: CGFloat, artHeight: Int, infoHeight: CGFloat) {
            let banner = DetailBannerLayout(artworkHeights: 64...limit) {
                Color.white.aspectRatio(16.0 / 9.0, contentMode: .fit)
                    .overlay { DetailArtworkShade() }
                    .frame(maxWidth: .infinity)
                Color.red.frame(height: infoHeight)
            }
            let renderer = ImageRenderer(content: banner)
            renderer.proposedSize = .init(width: width, height: nil)
            let image = renderer.cgImage!
            precondition(image.height == artHeight + Int(infoHeight))
            func brightness(_ y: Int) -> CGFloat {
                let point = CGRect(x: image.width / 2, y: y, width: 1, height: 1)
                let pixel = NSBitmapImageRep(cgImage: image.cropping(to: point)!)
                return pixel.colorAt(x: 0, y: 0)!.usingColorSpace(.sRGB)!.greenComponent
            }
            precondition(brightness(artHeight * 4 / 5) > 0.95)
            precondition(brightness(artHeight * 9 / 10) > 0.8)
            precondition(brightness(artHeight - 1) < 0.15)
        }
        check(width: 400, limit: 720, artHeight: 225, infoHeight: 180)
        check(width: 880, limit: 300, artHeight: 300, infoHeight: 400)
        check(width: 960, limit: 760, artHeight: 540, infoHeight: 120)
    }

    private actor AvatarProbe {
        var started = 0
        var cancelled = 0
        private var released = 0

        func release() { released = started }

        func fetch() async -> Data? {
            started += 1
            let attempt = started
            for _ in 0..<500 {
                if Task.isCancelled { cancelled += 1; return nil }
                if attempt <= released { return Data([UInt8(attempt)]) }
                try? await Task.sleep(for: .milliseconds(5))
            }
            fatalError("Avatar fetch was neither released nor cancelled")
        }
    }

    private static func checkEpisodeParents(_ source: MediaItem) {
        var episode = source
        episode.mediaType = .episode
        episode.grandparentId = "series"
        episode.grandparentTitle = "Dexter"
        episode.parentId = "season"
        episode.parentIndexNumber = 6
        episode.indexNumber = 10
        var detail = episode
        detail.grandparentId = nil
        detail.parentId = nil
        let links = EpisodeParents(item: detail, preview: episode)
        precondition(links.series == "Dexter" && links.seriesID == "series")
        precondition(links.season == "S6" && links.episode == "E10" && links.seasonID == "season")
        detail.serverId = "another-server"
        detail.parentIndexNumber = 0
        let copy = EpisodeParents(item: detail, preview: episode)
        precondition(copy.seriesID == nil && copy.seasonID == nil && copy.season == "S0")
    }

    static func checkAvatars() async throws {
        func waitFor(_ condition: () async -> Bool) async throws {
            for _ in 0..<200 {
                if await condition() { return }
                try await Task.sleep(for: .milliseconds(5))
            }
            fatalError("Timed out waiting for avatar consumers")
        }
        let probe = AvatarProbe()
        let cache = ProfileAvatarCache { _ in await probe.fetch() }
        let url = URL(string: "https://example.invalid/avatar")!
        let first = Task { await cache.refreshed("A", url: url) }
        let second = Task { await cache.refreshed("A", url: url) }
        try await waitFor { await cache.consumerCount("A", url: url) == 2 }
        first.cancel()
        try await waitFor { await cache.consumerCount("A", url: url) == 1 }
        try await waitFor { await probe.started == 1 }
        await probe.release()
        let firstResult = await first.value
        let secondResult = await second.value
        precondition(firstResult == nil && secondResult?.0 == Data([1]))

        let last = Task { await cache.refreshed("A", url: url) }
        try await waitFor { await probe.started == 2 }
        last.cancel()
        try await waitFor { await probe.cancelled == 1 }
        let lastResult = await last.value
        precondition(lastResult == nil)
        let replacement = Task { await cache.refreshed("A", url: url) }
        try await waitFor { await probe.started == 3 }
        await probe.release()
        let fresh = await replacement.value
        precondition(fresh?.0 == Data([3]) && fresh?.1 != secondResult?.1)
    }

    static func checkAdministration() {
        var dashboard = AdminDashboardSnapshot(serverId: "A", serverName: "A", activeSessions: [],
            activities: [], activitiesLoaded: false, recentHistory: [], libraries: [], shareableSections: [],
            shareableSectionsLoaded: true, sharedServersLoaded: true, users: [], totalHistoryCount: 0, historyLoaded: true)
        precondition(dashboard.recentPlaysHeading == "Recent Plays (0 total)")
        dashboard.recentHistory = [AdminHistoryEntry(historyId: "1", itemId: "film", title: "Movie", subtitle: nil,
            mediaType: "movie", userName: "Viewer", viewedAtEpoch: 0, thumbUrl: nil)]
        dashboard.totalHistoryCount = -1
        precondition(dashboard.recentPlaysHeading == "Recent Plays" && dashboard.recentHistory.count == 1)
        dashboard.totalHistoryCount = 42
        precondition(dashboard.recentPlaysHeading == "Recent Plays (42 total)")

        let now = Date()
        let sent = now.addingTimeInterval(-15)
        let requests = ["optimize": sent, "clean_bundles": sent]
        precondition(dashboard.pendingMaintenance(requests, now: now) == requests)
        dashboard.activitiesLoaded = true
        precondition(dashboard.pendingMaintenance(requests, now: sent) == requests)
        precondition(dashboard.pendingMaintenance(requests, now: now).isEmpty)
        for (title, action) in [("Optimizing database", "optimize"), ("Clean Bundles", "clean_bundles")] {
            dashboard.activities = [AdminActivity(uuid: "1", title: title, subtitle: "", progress: 5)]
            precondition(dashboard.pendingMaintenance(requests, now: now) == [action: sent])
        }

        let partial = CinlumError.ManagedUserCreated(userId: "7", recovery: "Set a PIN.")
        let uncertain = CinlumError.ManagedUserCreationUncertain(message: "Check for the profile before retrying.")
        precondition(AdminNotice(creationError: partial) == .warning("Plex created profile 7. Set a PIN."))
        precondition(AdminNotice(creationError: uncertain) == .warning("Check for the profile before retrying."))
        precondition(AdminNotice(creationError: CinlumError.Auth(message: "Rejected")) == nil)
        precondition(!AdminNotice.success("Created").isWarning && AdminNotice.warning("Incomplete").isWarning)
    }

    static func checkDiscovery() {
        let jellyfin = DiscoveredServer(id: "j", name: "Jellyfin", address: "jellyfin", serverType: .jellyfin)
        let emby = DiscoveredServer(id: "e", name: "Emby", address: "emby", serverType: .emby)
        precondition(AddServerSheet.matchingServers([jellyfin, emby], isEmby: false) == [jellyfin])
        precondition(AddServerSheet.matchingServers([jellyfin, emby], isEmby: true) == [emby])
        precondition(AddServerSheet.matchingServers([emby], isEmby: false).isEmpty)
    }

    static func checkTheme() {
        precondition(Color(hex: "E5A00D") == Color(red: 229 / 255, green: 160 / 255, blue: 13 / 255))
        precondition(Color(hex: " #e5a00d ") == Color(hex: "E5A00D"))
        for invalid in ["12zz34", "0x1234", "abcd", "abcdef0"] {
            precondition(Color(hex: invalid) == nil)
            precondition(CinlumTheme.accent(from: invalid) == CinlumTheme.accent(from: ""))
        }

        for (start, delta, expected) in [(19, -2, 18), (83, 2, 84), (18, -2, 18), (84, 2, 84),
                                         (21, -2, 19), (81, 2, 83)] {
            precondition(CinlumStepper<Int32>.adjusted(Int32(start), by: delta, in: 18...84) == Int32(expected))
        }
    }
}
