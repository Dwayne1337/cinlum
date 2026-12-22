import SwiftUI

extension DetailSources {
    func metadataTarget(selectedID: PlaybackVersion.ID?, server: String, item: String, preview: MediaItem?) -> MediaItem? {
        if let selectedID,
           let version = PlaybackVersion.choices(for: values).first(where: { $0.id == selectedID }) {
            return version.detail.item
        }
        // A refresh may replace a file while leaving the selected library item intact.
        func matches(_ candidate: MediaItem) -> Bool {
            candidate.serverId == (selectedID?.server ?? server) && candidate.id == (selectedID?.item ?? item)
        }
        if let source = values.first(where: { matches($0.item) }) { return source.item }
        if let preview, matches(preview) { return preview }
        return nil
    }
}

struct MediaDetailView: View {
    let serverId: String
    let itemId: String
    var previewItem: MediaItem? = nil

    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    #if os(iOS)
    @Environment(\.verticalSizeClass) private var heightClass
    private var compactHeight: Bool { heightClass == .compact }
    #endif
    @State private var mixTask: Task<Void, Never>?
    @State private var details = DetailSources()
    private var sources: [MediaDetail] { details.values }
    @State private var loadedID: String?
    @State private var isLoading = true
    @State private var loadError: String?
    @State private var retryID = UUID()
    @State private var selectedID: PlaybackVersion.ID?
    @State private var selectedChild: MediaItem?
    @State private var artworkUnavailable = false
    @State private var showQRLinkSheet = false
    @State private var editingItem: MediaItem?
    private var metadataTarget: MediaItem? {
        details.metadataTarget(selectedID: selectedID, server: serverId, item: itemId, preview: previewItem)
    }
    @State private var showSyncRuleSheet = false
    @State private var syncRuleWarning: String?

    private var versions: [PlaybackVersion] { PlaybackVersion.choices(for: sources) }
    private var selected: PlaybackVersion? {
        let options = versions
        return options.first { $0.id == selectedID }
            ?? options.first { $0.id.server == serverId && $0.id.item == itemId }
            ?? options.first
    }
    private var detail: MediaDetail? { selected?.detail ?? sources.first }
    private var item: MediaItem? { (detail?.item ?? previewItem).map(details.displayedItem) }
    private var hasHeroArtwork: Bool {
        guard let item, !artworkUnavailable, loadError == nil else { return false }
        return item.artUrl != nil || item.thumbUrl != nil
    }

    var body: some View {
        #if os(iOS)
        GeometryReader { proxy in
            // Only the artwork extends behind the camera in landscape.
            // A regular-height split view can report the entire sidebar as a leading inset.
            let inset = hasHeroArtwork && compactHeight ? max(proxy.safeAreaInsets.leading, proxy.safeAreaInsets.trailing) : 0
            detailContent(sideInset: inset)
                .ignoresSafeArea(.container, edges: hasHeroArtwork ? (compactHeight ? [.horizontal, .top] : .top) : [])
        }
        #else
        detailContent(sideInset: 0)
        #endif
    }

    private func detailContent(sideInset: CGFloat) -> some View {
        ScrollView {
            if let loadError {
                VStack(spacing: 12) {
                    Text(loadError).foregroundStyle(.secondary)
                    Button("Retry") { retryID = UUID() }
                }.padding()
            }
            if let item {
                VStack(alignment: .leading, spacing: 26) {
                    heroHeader(item, sideInset: sideInset)
                        .padding(.horizontal, -sideInset)

                    if let scores = detail?.trackerScores, !scores.isEmpty {
                        scoresBar(scores)
                    }

                    if versions.count > 1 || versions.contains(where: { $0.id.server != serverId || $0.id.item != itemId }) {
                        versionPicker
                    }

                    if let summary = item.summary, !summary.isEmpty {
                        DetailSynopsis(text: summary)
                            .id(summary)
                            .frame(maxWidth: CinlumLayout.tv(820, 1320), alignment: .leading)
                            .padding(.horizontal, CinlumLayout.inset)
                    }

                    // Children (Seasons, Episodes, Albums, Tracks)
                    if let children = detail?.children, !children.isEmpty {
                        childrenSection(item: item, children: details.displayedItems(children))
                    }

                    // Extras
                    if let extras = detail?.extras, !extras.isEmpty {
                        horizontalRow(title: "Extras", items: extras, style: .landscape)
                    }

                    // Cast & Crew
                    if let cast = detail?.cast, !cast.isEmpty {
                        PeopleRow(title: "Cast & Crew", credits: cast, server: item.serverId)
                    }

                    // Related
                    if let related = detail?.related, !related.isEmpty {
                        horizontalRow(title: "More Like This", items: related, style: .poster)
                    }
                }
                .padding(.horizontal, sideInset)
                .padding(.bottom, 48)
            } else if isLoading {
                ProgressView("Loading details...")
                    .frame(maxWidth: .infinity, minHeight: 400)
            } else if loadError == nil {
                ContentUnavailableView("Details Unavailable", systemImage: "film")
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(hasHeroArtwork ? .hidden : .automatic, for: .navigationBar)
        .detailScrollEdge(hasArtwork: hasHeroArtwork)
        #elseif os(macOS)
        .ignoresSafeArea(edges: .top)
        #endif
        .onDisappear { mixTask?.cancel() }
        .navigationDestination(item: $selectedChild) { child in
            MediaDetailView(serverId: child.serverId, itemId: child.id, previewItem: child)
        }
        .task(id: "\(serverId)::\(itemId)::\(retryID)") {
            let key = "\(serverId)::\(itemId)"
            if loadedID != key {
                loadedID = key
                selectedID = nil
                details = DetailSources()
                artworkUnavailable = false
            }
            isLoading = true
            let request = details.begin()
            loadError = nil
            let primary: MediaDetail?
            do {
                primary = try await appState.engine.getMediaDetail(serverId: serverId, itemId: itemId)
            } catch {
                guard !Task.isCancelled else { return }
                loadError = error.userFacingMessage
                primary = nil
            }
            guard !Task.isCancelled else { return }
            isLoading = false
            guard let seed = primary?.item ?? previewItem else { return }
            if let primary { details.publish(primary, request: request) }
            let others = await PlaybackVersion.otherCopies(of: seed, preview: previewItem, engine: appState.engine)
            guard !Task.isCancelled else { return }
            details.replaceCopies(others, primary: key, request: request)
        }
        .sheet(isPresented: $showQRLinkSheet) {
            if let item {
                DeepLinkQRSheet(
                    title: item.title,
                    link: appState.engine.buildItemDeepLink(serverId: item.serverId, itemId: item.id, profile: appState.activeProfile?.name)
                )
            }
        }
        .sheet(item: $editingItem) { target in
            EditMetadataSheet(item: target) {
                Task { await refreshSource(target) }
            }
        }
        .sheet(isPresented: $showSyncRuleSheet, onDismiss: {
            if let syncRuleWarning {
                appState.errorBanner = syncRuleWarning
                self.syncRuleWarning = nil
            }
        }) {
            if let item {
                CreateSyncRuleSheet(item: item, refreshWarning: $syncRuleWarning)
            }
        }
    }

    private func refreshSource(_ item: MediaItem) async {
        let page = loadedID
        let request = details.begin()
        if let updated = try? await appState.engine.getMediaDetail(serverId: item.serverId, itemId: item.id),
           loadedID == page, !Task.isCancelled {
            details.publish(updated, request: request)
        }
    }

    private var versionPicker: some View {
        let options = versions
        let currentID = selected?.id
        let severalServers = Set(options.map { $0.id.server }).count > 1
        return VStack(alignment: .leading, spacing: 10) {
            Text("Versions").font(.headline).padding(.horizontal, CinlumLayout.inset)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: CinlumLayout.tv(10, 32)) {
                    ForEach(options) { option in
                        let source = option.detail.item
                        let active = option.id == currentID
                        let format = [option.resolution, option.version.videoCodec].compactMap { $0 }.joined(separator: " · ")
                        let info = [option.version.audioCodec, option.version.sizeBytes.map(formatBytes)].compactMap { $0 }
                        Button {
                            selectedID = option.id
                            artworkUnavailable = false
                        } label: {
                            VStack(alignment: .leading, spacing: 5) {
                                HStack(spacing: 6) {
                                    Image(systemName: active ? "checkmark.circle.fill" : "circle")
                                        .foregroundStyle(active ? Color.accentColor : Color.secondary)
                                    Text(format.isEmpty ? option.version.title : format).font(.subheadline.bold())
                                }
                                Text(source.libraryTitle ?? source.serverName).font(.subheadline)
                                if severalServers && source.libraryTitle != nil {
                                    Text(appState.sourceName(source.serverId, fallback: source.serverName)).font(.caption)
                                }
                                if !info.isEmpty {
                                    Text(info.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            .lineLimit(1)
                            .padding(12)
                            .background(active ? Color.accentColor.opacity(0.12) : Color.secondary.opacity(0.1),
                                        in: RoundedRectangle(cornerRadius: 14))
                            .overlay(RoundedRectangle(cornerRadius: 14).stroke(active ? Color.accentColor : .clear))
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(active ? .isSelected : [])
                    }
                }
                .padding(.horizontal, CinlumLayout.inset)
                .padding(.vertical, CinlumLayout.tv(1, 16))
            }
        }
    }

    private func heroHeader(_ item: MediaItem, sideInset: CGFloat) -> some View {
        let hasArtwork = hasHeroArtwork
        return DetailBannerLayout {
            DetailArtwork(url: (item.artUrl ?? item.thumbUrl).flatMap(URL.init(string:))) {
                artworkUnavailable = true
            }

            #if !os(iOS)
            HStack(alignment: .bottom, spacing: CinlumLayout.tv(22, 52)) {
                if let thumb = item.thumbUrl, let url = URL(string: thumb) {
                    AsyncImage(url: url) { phase in
                        if case .success(let img) = phase {
                            img.resizable().aspectRatio(contentMode: .fill)
                        } else {
                            Color.gray.opacity(0.2)
                        }
                    }
                    .frame(width: item.mediaType == .album || item.mediaType == .artist ? CinlumLayout.tv(170, 300) : CinlumLayout.tv(145, 260),
                           height: item.mediaType == .album || item.mediaType == .artist ? CinlumLayout.tv(170, 300) : CinlumLayout.tv(215, 390))
                    .cornerRadius(12)
                    .shadow(radius: 16)
                }

                metadata(item)
            }
            .padding(28)
            #else
            metadata(item)
                .padding(.horizontal, CinlumLayout.inset + sideInset)
                .padding(.bottom, 24)
                .padding(.top, hasArtwork ? (compactHeight ? 72 : 150) : 24)
                .environment(\.colorScheme, .dark)
            #endif
        }
        .frame(maxWidth: .infinity)
        .background(Color.black)
    }

    private func metadata(_ item: MediaItem) -> some View {
        let choice = selected
        let badges = choice?.badges ?? item.badges
        return VStack(alignment: .leading, spacing: 10) {
            if item.mediaType == .episode {
                EpisodeHierarchy(item: item, preview: previewItem)
            }
            HStack(spacing: 6) {
                if let res = badges.resolution { BadgePill(text: res) }
                if badges.isDolbyVision { BadgePill(text: "Dolby Vision", tint: .indigo) }
                else if badges.isHdr { BadgePill(text: "HDR", tint: .orange) }
                if let audio = badges.audioCodec {
                    BadgePill(text: "\(audio) \(badges.audioChannels ?? "")".trimmingCharacters(in: .whitespaces))
                }
                if badges.isAtmos { BadgePill(text: "Atmos", tint: .blue) }
            }

            Text(item.title)
                .font(.system(size: CinlumLayout.tv(32, 58), weight: .heavy, design: .rounded))
                .foregroundStyle(.white)

            let facts = [item.year.map(String.init), item.contentRating, item.durationMs > 0 ? formatDurationMs(item.durationMs) : nil].compactMap { $0 }
            HStack(spacing: 10) {
                if !facts.isEmpty { Text(facts.joined(separator: "  •  ")) }
                if let rating = item.audienceRating ?? item.rating {
                    Text("★ \(rating, format: .number.precision(.fractionLength(1)))")
                        .foregroundStyle(.yellow)
                }
            }
            .font(.subheadline)
            .foregroundStyle(.white.opacity(0.85))

            if !item.genres.isEmpty {
                Text(item.genres.prefix(4).joined(separator: "  •  "))
                    .font(.caption)
                    .foregroundStyle(.white.opacity(0.7))
            }

            // Action Buttons
            HStack(spacing: CinlumLayout.tv(10, 48)) {
                if item.mediaType != .collection && item.mediaType != .playlist {
                    Button {
                        if item.mediaType == .album || item.mediaType == .artist {
                            let children = loadError == nil ? detail?.children : nil
                            Task { await appState.playMedia(item, scene: scene, collectionChildren: children) }
                        } else if item.mediaType == .show {
                            selectedChild = detail?.children.first
                        } else if item.mediaType == .season {
                            if let episode = details.nextEpisode(in: detail?.children ?? []) {
                                Task { await appState.playMedia(episode, scene: scene) }
                            }
                        } else {
                            Task {
                                await appState.launchPlayback(
                                    serverId: item.serverId,
                                    itemId: item.id,
                                    item: item,
                                    versionId: choice?.version.id,
                                    scene: scene
                                )
                            }
                        }
                    } label: {
                        Label(item.mediaType == .show ? "Seasons" : (item.viewOffsetMs > 0 ? "Resume" : "Play"), systemImage: item.mediaType == .show ? "list.bullet" : "play.fill")
                            .labelStyle(.titleAndIcon)
                            .fixedSize(horizontal: true, vertical: false)
                            .font(.system(size: CinlumLayout.tv(14, 30), weight: .bold))
                            #if !os(tvOS)
                            .foregroundStyle(.black)
                            .padding(.horizontal, 14)
                            .frame(minHeight: 44)
                            .background(.white, in: Capsule())
                            #endif
                    }
                    .disabled((item.mediaType == .show || item.mediaType == .season) && detail?.children.isEmpty != false)
                    #if !os(tvOS)
                    .buttonStyle(.plain)
                    #endif
                }

                if item.mediaType == .album || item.mediaType == .artist {
                    Button {
                        mixTask?.cancel()
                        mixTask = appState.startInstantMix(for: item, scene: scene)
                    } label: {
                        Label("Instant Mix", systemImage: "sparkles")
                    }
                    .buttonStyle(.bordered)
                }

                Button {
                    guard let action = appState.mediaAction(for: item) else { return }
                    let page = loadedID
                    let change = appState.toggleWatched(item, action: action)
                    Task {
                        guard await change.value, action.revision == appState.profileRevision, loadedID == page else { return }
                        details.acknowledgeWatchChange(item)
                        await refreshSource(item)
                    }
                } label: {
                    Label(item.isWatched ? "Watched" : "Mark Watched", systemImage: item.isWatched ? "checkmark.circle.fill" : "checkmark.circle")
                }
                .buttonStyle(.bordered)

                Button {
                    guard let action = appState.mediaAction(for: item) else { return }
                    Task {
                        await appState.enqueue(item, action: action, versionID: choice?.version.id)
                    }
                } label: {
                    Label("Download", systemImage: "arrow.down.circle")
                }
                .buttonStyle(.bordered)

                Menu {
                    Button("Show cinlum:// Link & QR", systemImage: "qrcode") { showQRLinkSheet = true }
                    if let target = metadataTarget, target.serverType == .plex {
                        Button("Edit Metadata on " + target.serverName, systemImage: "pencil") { editingItem = target }
                    }
                    if item.mediaType == .show {
                        Button("Save Sync Rule (No Automatic Downloads)", systemImage: "arrow.triangle.2.circlepath") { showSyncRuleSheet = true }
                    }
                    if let key = item.plexDiscoverKey, appState.servers.contains(where: { $0.serverType == .plex }) {
                        Button("Add to Watchlist", systemImage: "bookmark") {
                            appState.addToWatchlist(key)
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.title3)
                }
                .accessibilityLabel("More actions")
                .frame(width: 44, height: 44)
            }
            #if os(iOS)
            .labelStyle(.iconOnly)
            .controlSize(.regular)
            .tint(.white)
            #endif
            .padding(.top, 4)
        }
    }

    private func scoresBar(_ scores: [TrackerScore]) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 12) {
                ForEach(scores, id: \.source) { s in
                    VStack(spacing: 2) {
                        Text(s.source.uppercased()).font(.system(size: CinlumLayout.tv(10, 20), weight: .bold)).foregroundStyle(.secondary)
                        Text(s.value).font(.system(size: CinlumLayout.tv(15, 30), weight: .heavy))
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(CinlumTheme.surface(for: appState.settings.themeMode), in: RoundedRectangle(cornerRadius: 10))
                }
            }
            .padding(.horizontal, CinlumLayout.inset)
        }
    }

    private func childrenSectionTitle(for type: MediaType) -> String {
        switch type {
        case .show: return "Seasons"
        case .season: return "Episodes"
        case .album: return "Tracks"
        default: return "Items"
        }
    }

    @ViewBuilder
    private func childrenSection(item: MediaItem, children: [MediaItem]) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(childrenSectionTitle(for: item.mediaType))
                .font(.title3.bold())
                .padding(.horizontal, CinlumLayout.inset)

            let entries = children.enumerated().map { DetailEntry(position: $0.offset, item: $0.element) }
            if item.mediaType == .album {
                VStack(spacing: 4) {
                    ForEach(entries) { entry in
                        let idx = entry.position
                        let track = entry.item
                        let trackNum = track.indexNumber.map(Int.init) ?? (idx + 1)
                        HStack(spacing: 12) {
                            Button {
                                Task { await appState.musicPlayer.playTracks(children, startIndex: idx, scene: scene) }
                            } label: {
                                HStack(spacing: 12) {
                                    Text("\(trackNum)")
                                        .font(.caption.monospacedDigit())
                                        .foregroundStyle(.secondary)
                                        .frame(width: 24)
                                    Text(track.title).fontWeight(.medium)
                                    Spacer()
                                    Text(formatDurationMs(track.durationMs))
                                        .font(.caption.monospacedDigit())
                                        .foregroundStyle(.secondary)
                                }.contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            Button {
                                appState.musicPlayer.addToQueue(track)
                            } label: {
                                Image(systemName: "text.badge.plus")
                            }
                            .buttonStyle(.plain)
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 9)
                        .background(CinlumTheme.surface(for: appState.settings.themeMode).opacity(0.6), in: RoundedRectangle(cornerRadius: 8))

                    }
                }
                .padding(.horizontal, CinlumLayout.inset)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(spacing: 16) {
                        ForEach(entries) { entry in
                            let child = entry.item
                            detailCard(child, style: child.mediaType == .episode ? .landscape : .poster)
                        }
                    }
                    .padding(.horizontal, CinlumLayout.inset)
                }
            }
        }
    }

    private func detailCard(_ child: MediaItem, style: MediaCardView.CardStyle) -> some View {
        MediaCardView(
            item: child,
            style: style,
            onTap: { selectedChild = child },
            onPlay: { Task { await appState.playMedia(child, scene: scene) } },
            onWatchedChanged: { [page = loadedID] updated in
                guard loadedID == page else { return }
                details.acknowledgeWatched(updated.isWatched, for: updated)
            }
        )
    }

    private func horizontalRow(title: String, items: [MediaItem], style: MediaCardView.CardStyle) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).cinlumText(.section).padding(.horizontal, CinlumLayout.inset)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 16) {
                    ForEach(details.displayedItems(items), id: \.scopedID) { child in
                        detailCard(child, style: style)
                    }
                }
                .padding(.horizontal, CinlumLayout.inset)
            }
        }
    }
}

// Keep the full image pinned to the top. On narrow screens and at large
// text sizes the controls can extend below it without changing its aspect ratio.
struct DetailBannerLayout: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil }
        let fit = ProposedViewSize(width: width, height: nil)
        let sizes = subviews.map { $0.sizeThatFits(fit) }
        return CGSize(width: width ?? sizes.map(\.width).max() ?? 0,
                      height: sizes.map(\.height).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let fit = ProposedViewSize(width: bounds.width, height: nil)
        subviews[0].place(at: CGPoint(x: bounds.minX, y: bounds.minY), anchor: .topLeading, proposal: fit)
        subviews[1].place(at: CGPoint(x: bounds.minX, y: bounds.maxY), anchor: .bottomLeading, proposal: fit)
    }
}

struct DetailArtwork: View {
    let url: URL?
    var onFailure: () -> Void = {}

    var body: some View {
        AsyncImage(url: url) { phase in
            switch phase {
            case .success(let image):
                image.resizable().scaledToFit()
            case .failure:
                Color.black.frame(height: 0).onAppear(perform: onFailure)
            default:
                if url != nil {
                    Color(white: 0.09).aspectRatio(16.0 / 9.0, contentMode: .fit)
                } else {
                    Color.black.frame(height: 0)
                }
            }
        }
        .frame(maxWidth: .infinity)
        .overlay {
            LinearGradient(stops: [
                .init(color: .black.opacity(0.38), location: 0),
                .init(color: .clear, location: 0.2),
                .init(color: .black.opacity(0.12), location: 0.46),
                .init(color: .black.opacity(0.7), location: 0.76),
                .init(color: .black, location: 1)
            ], startPoint: .top, endPoint: .bottom)
            #if os(tvOS)
            TVArtworkShade()
            #endif
        }
        .accessibilityHidden(true)
    }
}

struct DetailSynopsis: View {
    let text: String
    @State private var expanded = false

    static func preview(_ text: String) -> String? {
        var sentences = 0
        var end: String.Index?
        text.enumerateSubstrings(in: text.startIndex..<text.endIndex, options: [.bySentences, .substringNotRequired]) {
            _, range, _, stop in
            sentences += 1
            if sentences == 2 {
                end = range.upperBound
                stop = true
            }
        }
        guard let end, text[end...].contains(where: { !$0.isWhitespace }) else { return nil }
        return text[..<end].trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        let short = Self.preview(text)
        VStack(alignment: .leading, spacing: 0) {
            Text(expanded ? text : short ?? text)
                .font(.body)
                .foregroundStyle(.secondary)
                .lineSpacing(4)
                .fixedSize(horizontal: false, vertical: true)
            if short != nil {
                Button {
                    expanded.toggle()
                } label: {
                    Label(expanded ? "Read less" : "Read more", systemImage: expanded ? "chevron.up" : "chevron.down")
                        .font(.subheadline.weight(.semibold))
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityIdentifier("detail.synopsis.toggle")
            }
        }
    }
}

struct EpisodeParents {
    let series: String?
    let seriesID: String?
    let season: String?
    let seasonID: String?
    let episode: String?

    init(item: MediaItem, preview: MediaItem?) {
        // A selected copy may live on a different server with unrelated IDs.
        let fallback = preview?.scopedID == item.scopedID ? preview : nil
        func nonempty(_ value: String?) -> String? {
            guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
            return trimmed
        }
        seriesID = nonempty(item.grandparentId) ?? nonempty(fallback?.grandparentId)
        seasonID = nonempty(item.parentId) ?? nonempty(fallback?.parentId)
        series = nonempty(item.grandparentTitle) ?? nonempty(fallback?.grandparentTitle) ?? (seriesID == nil ? nil : "Series")
        season = (item.parentIndexNumber ?? fallback?.parentIndexNumber).map { "S\($0)" }
            ?? nonempty(item.parentTitle) ?? nonempty(fallback?.parentTitle) ?? (seasonID == nil ? nil : "Season")
        episode = (item.indexNumber ?? fallback?.indexNumber).map { "E\($0)" }
    }
}

#if os(iOS)
private extension View {
    @ViewBuilder func detailScrollEdge(hasArtwork: Bool) -> some View {
        if #available(iOS 26, *) {
            scrollEdgeEffectHidden(hasArtwork, for: .top)
        } else {
            self
        }
    }
}
#endif

private struct EpisodeHierarchy: View {
    let item: MediaItem
    let preview: MediaItem?

    var body: some View {
        let parents = EpisodeParents(item: item, preview: preview)
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 16) { links(parents) }
                .fixedSize(horizontal: true, vertical: false)
            VStack(alignment: .leading, spacing: 0) { links(parents) }
        }
        .font(.headline)
        #if !os(tvOS)
        .foregroundStyle(.white)
        .buttonStyle(.plain)
        #endif
    }

    @ViewBuilder private func links(_ parents: EpisodeParents) -> some View {
        if let series = parents.series {
            parentLink(series, id: parents.seriesID, identifier: "detail.series")
        }
        let number = [parents.season, parents.episode].compactMap { $0 }.joined(separator: " – ")
        if !number.isEmpty {
            parentLink(number, id: parents.seasonID, identifier: "detail.season")
        }
    }

    @ViewBuilder private func parentLink(_ label: String, id: String?, identifier: String) -> some View {
        if let id, id != item.id {
            NavigationLink {
                MediaDetailView(serverId: item.serverId, itemId: id)
            } label: {
                HStack(spacing: 5) {
                    Text(label)
                    Image(systemName: "chevron.forward").font(.caption.bold()).accessibilityHidden(true)
                }
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
            }
            .accessibilityIdentifier(identifier)
        } else {
            Text(label)
        }
    }
}

struct DeepLinkQRSheet: View {
    let title: String
    let link: String
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 16) {
            Text(link.hasPrefix("cinlum://") ? "cinlum:// Link" : "Room Code").font(.title3.bold())
            Text(title).foregroundStyle(.secondary)
            if let img = QRCodeRenderer.makeImage(from: link) {
                Image(platformImage: img)
                    .interpolation(.none)
                    .resizable()
                    .frame(width: CinlumLayout.tv(180, 320), height: CinlumLayout.tv(180, 320))
                    .cornerRadius(12)
            }
            Text(link)
                .font(.system(size: CinlumLayout.tv(11, 22), design: .monospaced))
                .cinlumTextSelectable()
                .padding(8)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
            HStack {
                if PlatformPasteboard.isSupported {
                    Button("Copy Link") { PlatformPasteboard.copy(link) }
                        .cinlumProminent()
                }
                Button("Close") { dismiss() }
            }
        }
        .padding(24)
        .cinlumSheetSize(width: CinlumLayout.tv(380, 960))
    }
}

struct EditMetadataSheet: View {
    let item: MediaItem
    let onSaved: () -> Void
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    @State private var title: String
    @State private var summary: String
    @State private var tagline: String
    @State private var year: String
    @State private var saveError: String?
    @State private var isSaving = false

    init(item: MediaItem, onSaved: @escaping () -> Void) {
        self.item = item
        self.onSaved = onSaved
        _title = State(initialValue: item.title)
        _summary = State(initialValue: item.summary ?? "")
        _tagline = State(initialValue: item.tagline ?? "")
        _year = State(initialValue: item.year.map(String.init) ?? "")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Edit Metadata").font(.title3.bold())
            Form {
                TextField("Title", text: $title)
                TextField("Tagline", text: $tagline)
                TextField("Year", text: $year)
                #if os(tvOS)
                TextField("Summary", text: $summary)
                #else
                TextEditor(text: $summary).frame(height: 100)
                #endif
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Save") {
                    guard !isSaving else { return }
                    let payload: MetadataEditFields
                    do {
                        guard let changes = try MetadataEditFields.changes(to: item, title: title, summary: summary,
                                                                          tagline: tagline, year: year) else {
                            dismiss()
                            return
                        }
                        payload = changes
                    } catch { saveError = error.userFacingMessage; return }
                    isSaving = true
                    Task {
                        defer { isSaving = false }
                        do {
                            try await appState.engine.editMetadataFields(serverId: item.serverId, itemId: item.id, payload: payload)
                            onSaved()
                            dismiss()
                        } catch { saveError = error.userFacingMessage }
                    }
                }
                .cinlumProminent().disabled(isSaving)
            }
            if let saveError { Text(saveError).foregroundStyle(.red) }
        }
        .padding(20)
        .cinlumSheetSize(width: CinlumLayout.tv(460, 1080))
    }
}

struct CreateSyncRuleSheet: View {
    let item: MediaItem
    @Binding var refreshWarning: String?
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss
    @State private var saveError: String?
    @State private var keepCount = 3
    @State private var includeSpecials = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Save Sync Rule").font(.title3.bold())
            Text("Saved rules do not download episodes yet. Download episodes manually from their detail pages.")
            Text(item.title).foregroundStyle(.secondary)
            CinlumStepper(
                label: "Keep \(keepCount) Unwatched Episodes",
                value: $keepCount,
                range: 1...20,
                step: 1
            )
            if let saveError { Text(saveError).foregroundStyle(.red) }
            Toggle("Include Specials", isOn: $includeSpecials)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Create Rule") {
                    guard let profile = appState.activeProfile?.id, (try? appState.engine.activeProfile().id) == profile else {
                        saveError = "Select a profile before saving this rule."
                        return
                    }
                    let rule = SyncRule(
                        id: UUID().uuidString,
                        serverId: item.serverId,
                        itemId: item.id,
                        title: item.title,
                        keepUnwatchedCount: Int32(keepCount),
                        includeSpecials: includeSpecials,
                        profileId: profile,
                        enabled: true
                    )
                    do {
                        refreshWarning = try appState.createSyncRule(rule)
                        dismiss()
                    } catch { saveError = error.userFacingMessage }
                }
                .cinlumProminent()
            }
        }
        .padding(20)
        .cinlumSheetSize(width: CinlumLayout.tv(380, 960))
    }
}
