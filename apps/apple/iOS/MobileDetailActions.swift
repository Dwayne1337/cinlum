import SwiftUI

struct MobileDetailActions: View {
    let item: MediaItem
    let preview: MediaItem?
    let versionID: String?
    let season: MediaItem?
    let episodes: [MediaItem]
    let metadataTarget: MediaItem?
    let changingWatched: Bool
    let markWatched: (Bool) -> Void
    let edit: (MediaItem) -> Void
    let showQR: () -> Void
    let saveRule: () -> Void

    @EnvironmentObject private var appState: AppState
    @Environment(\.playbackScene) private var scene
    @State private var changingWatchlist = false
    @State private var queueing = false
    @State private var confirmDownload = false

    private var seasonEpisodes: [MediaItem] { season?.seasonEpisodes(in: episodes) ?? [] }
    private var canDownload: Bool { item.canDownload || !seasonEpisodes.isEmpty }
    private var downloadTitle: String { item.canDownload ? "Download" : "Download Season" }

    var body: some View {
        HStack(spacing: 10) {
            if item.canMarkWatched {
                Button { markWatched(!item.isWatched) } label: {
                    icon(item.isWatched ? "checkmark.circle.fill" : "checkmark.circle", active: item.isWatched)
                }
                .accessibilityLabel(item.isWatched ? "Mark Unwatched" : "Mark Watched")
                .accessibilityIdentifier("detail.watched")
                .disabled(changingWatched)
            }
            if canDownload {
                Button(action: download) { icon("arrow.down.to.line") }
                    .accessibilityLabel(downloadTitle)
                    .accessibilityIdentifier("detail.download")
                    .disabled(queueing)
            }
            Menu {
                statusActions
                playbackActions
                navigationActions
                Section {
                    if canDownload {
                        Button(downloadTitle, systemImage: "arrow.down.to.line", action: download)
                            .disabled(queueing)
                    }
                    if item.mediaType == .show {
                        Button("Save Sync Rule", systemImage: "arrow.triangle.2.circlepath", action: saveRule)
                    }
                    shareMenu
                    if let target = metadataTarget, target.serverType == .plex {
                        Button("Edit Metadata", systemImage: "pencil") { edit(target) }
                    }
                }
            } label: {
                icon("ellipsis")
            }
            .menuOrder(.fixed)
            .accessibilityLabel("More actions")
            .accessibilityIdentifier("detail.more")
        }
        .buttonStyle(.plain)
        .confirmationDialog("Download \(season?.title ?? "season")?", isPresented: $confirmDownload,
                            titleVisibility: .visible) {
            if let season {
                let entries = seasonEpisodes
                Button(entries.count == 1 ? "Download 1 Episode" : "Download \(entries.count) Episodes") {
                    guard !entries.isEmpty, let action = appState.mediaAction(for: season) else { return }
                    queueing = true
                    Task {
                        await appState.enqueueSeason(season, episodes: entries, action: action)
                        queueing = false
                    }
                }
            }
            Button("Cancel", role: .cancel) {}
        }
    }

    private func icon(_ symbol: String, active: Bool = false) -> some View {
        Image(systemName: symbol)
            .font(.system(size: 19, weight: .semibold))
            .foregroundStyle(active ? CinlumTheme.accent(from: appState.settings.accentHex) : Color.white)
            .frame(width: 44, height: 44)
            .background(.white.opacity(0.12), in: Circle())
            .contentShape(Rectangle())
    }

    @ViewBuilder private var statusActions: some View {
        Section {
            if item.canMarkWatched && !item.isWatched {
                Button("Mark Watched", systemImage: "checkmark.circle") { markWatched(true) }
                    .disabled(changingWatched)
            }
            if item.canMarkUnwatched {
                Button("Mark Unwatched", systemImage: "eye.slash") { markWatched(false) }
                    .disabled(changingWatched)
            }
            if item.serverType != .plex {
                let favorite = appState.isFavorite(item)
                Button(favorite ? "Unfavorite" : "Add to Favorites", systemImage: favorite ? "heart.slash" : "heart") {
                    appState.toggleFavorite(item)
                }
            }
            if let key = item.plexDiscoverKey, appState.servers.contains(where: { $0.serverType == .plex }) {
                let action = WatchlistAction(feed: appState.exploreResult, key: key)
                if action == .refresh {
                    Button("Refresh watchlist", systemImage: "arrow.clockwise") {
                        Task { await appState.refreshExplore() }
                    }
                    .disabled(changingWatchlist || appState.isLoadingExplore)
                } else {
                    Button(action == .remove ? "Remove from Watchlist" : "Add to Watchlist",
                           systemImage: action == .remove ? "bookmark.slash" : "bookmark") {
                        let revision = appState.profileRevision
                        changingWatchlist = true
                        Task {
                            await appState.setWatchlist(key, add: action == .add, revision: revision)
                            changingWatchlist = false
                        }
                    }
                    .disabled(changingWatchlist || appState.isLoadingExplore)
                }
            }
        }
    }

    @ViewBuilder private var playbackActions: some View {
        if item.mediaType == .season, let first = seasonEpisodes.first {
            Section {
                Button("Play from Start", systemImage: "backward.end.fill") { start(first) }
                if seasonEpisodes.count > 1 {
                    Button("Random Episode", systemImage: "shuffle") {
                        if let episode = seasonEpisodes.randomElement() { start(episode) }
                    }
                }
            }
        } else if [.episode, .movie, .clip].contains(item.mediaType), item.viewOffsetMs > 0 {
            Button("Play from Start", systemImage: "backward.end.fill") { start(item, version: versionID) }
        } else if item.mediaType == .track && appState.musicPlayer.currentTrack != nil {
            Button("Play Next", systemImage: "text.insert") { appState.musicPlayer.playNext(item) }
            Button("Add to Queue", systemImage: "text.append") { appState.musicPlayer.addToQueue(item) }
        }
    }

    @ViewBuilder private var navigationActions: some View {
        let parents = EpisodeParents(item: item, preview: preview)
        if item.mediaType == .season || item.mediaType == .episode {
            let isSeason = item.mediaType == .season
            if let id = isSeason ? parents.seasonID : parents.seriesID, id != item.id {
                NavigationLink {
                    MediaDetailView(serverId: item.serverId, itemId: id, initialSeasonID: isSeason ? item.id : parents.seasonID,
                                    isPlexParent: item.serverType == .plex)
                } label: { Label("View Series", systemImage: "tv") }
            }
            if !isSeason, let id = parents.seasonID, id != item.id {
                NavigationLink {
                    MediaDetailView(serverId: item.serverId, itemId: id, isPlexParent: item.serverType == .plex)
                } label: { Label("View Season", systemImage: "rectangle.stack") }
            }
        } else if item.mediaType == .show, let season {
            NavigationLink {
                MediaDetailView(serverId: season.serverId, itemId: season.id, previewItem: season)
            } label: { Label("Season Details", systemImage: "rectangle.stack") }
        }
    }

    private var shareMenu: some View {
        Menu("Share", systemImage: "square.and.arrow.up") {
            let link = appState.engine.buildItemDeepLink(serverId: item.serverId, itemId: item.id,
                                                         profile: appState.activeProfile?.name)
            ShareLink(item: link)
            Button("Copy Link", systemImage: "link") { PlatformPasteboard.copy(link) }
            Button("Show QR Code", systemImage: "qrcode", action: showQR)
        }
    }

    private func start(_ entry: MediaItem, version: String? = nil) {
        Task {
            await appState.launchPlayback(serverId: entry.serverId, itemId: entry.id, item: entry,
                                          versionId: version, fromBeginning: true, scene: scene)
        }
    }

    private func download() {
        guard !queueing else { return }
        guard item.canDownload else { confirmDownload = true; return }
        guard let action = appState.mediaAction(for: item) else { return }
        queueing = true
        Task {
            await appState.enqueue(item, action: action, versionID: versionID)
            queueing = false
        }
    }
}
