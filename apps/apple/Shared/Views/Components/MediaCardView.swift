import SwiftUI

struct MediaCardView: View {
    let item: MediaItem
    var style: CardStyle = .poster
    var gridWidth: CGFloat? = nil
    var onTap: () -> Void
    var onPlay: (() -> Void)? = nil
    var onWatchedChanged: ((MediaItem) -> Void)? = nil

    @EnvironmentObject private var appState: AppState
    #if os(iOS)
    @State private var showActions = false
    @State private var afterDismiss: (() -> Void)?
    #endif
    @State private var showLink = false
    @State private var isHovered = false
    #if os(tvOS)
    @FocusState private var isFocused: Bool
    #endif

    private var playAction: (() -> Void)? {
        item.mediaType == .collection ? nil : onPlay
    }

    private var isHighlighted: Bool {
        #if os(tvOS)
        return isFocused
        #else
        return isHovered
        #endif
    }

    enum CardStyle {
        case poster     // 2:3
        case landscape  // 16:9 (Continue Watching / Episodes)
        case square     // 1:1 (Music)
        case episodeRow
    }

    private var dimensions: CGSize {
        if let gridWidth {
            return CGSize(width: gridWidth, height: style == .square ? gridWidth : gridWidth * 1.5)
        }
        #if os(iOS)
        let scale: CGFloat = appState.settings.forceTvMode ? 1.22 : 0.78
        #else
        let scale: CGFloat = CinlumLayout.tv(1, 1.6) * (appState.settings.forceTvMode ? 1.22 : 1)
        #endif
        switch style {
        case .poster: return CGSize(width: 158 * scale, height: 237 * scale)
        case .landscape: return CGSize(width: 280 * scale, height: 158 * scale)
        case .square: return CGSize(width: 164 * scale, height: 164 * scale)
        case .episodeRow: return CGSize(width: 128, height: 72)
        }
    }

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var progress: Double {
        guard item.durationMs > 0, item.viewOffsetMs > 0 else { return 0 }
        return min(1.0, Double(item.viewOffsetMs) / Double(item.durationMs))
    }

    private var episodeRow: some View {
        HStack(spacing: 12) {
            artworkView
                .frame(width: dimensions.width, height: dimensions.height)
                .overlay(alignment: .topTrailing) {
                    if item.isWatched {
                        Image(systemName: "checkmark.circle.fill")
                            .foregroundStyle(.black, accentColor)
                            .background(.black, in: Circle()).padding(6)
                    }
                }
                .overlay(alignment: .bottomLeading) {
                    if progress > 0 && !item.isWatched {
                        Rectangle().fill(accentColor).frame(width: dimensions.width * progress, height: 3)
                    }
                }
                .clipShape(RoundedRectangle(cornerRadius: 9))
            VStack(alignment: .leading, spacing: 4) {
                let number = item.indexNumber.map { "E\($0) · " } ?? ""
                Text(number + item.title).font(.subheadline.bold()).lineLimit(2)
                if item.durationMs > 0 {
                    Text(formatDurationMs(item.durationMs)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                if let summary = item.summary, !summary.isEmpty {
                    Text(summary).font(.caption).lineLimit(2).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var poster: some View {
        VStack(alignment: .leading, spacing: gridWidth == nil ? 8 : 5) {
            // Strictly fixed-size poster/backdrop container — no Spacer overflow!
            ZStack(alignment: .bottomLeading) {
                artworkView
                    .frame(width: dimensions.width, height: dimensions.height)
                    .clipped()

                // Subtle top scrim for legible badges
                LinearGradient(
                    colors: [.black.opacity(0.45), .clear],
                    startPoint: .top,
                    endPoint: .center
                )
                .frame(width: dimensions.width, height: dimensions.height)
                .allowsHitTesting(false)

                // Top-left resolution/HDR badges & top-right watched check
                VStack(spacing: 0) {
                    HStack(spacing: 4) {
                        if let res = item.badges.resolution {
                            BadgePill(text: res, tint: .black.opacity(0.68))
                        }
                        if dimensions.width >= 126 || item.badges.resolution == nil {
                            if item.badges.isDolbyVision {
                                BadgePill(text: "DV", tint: .indigo.opacity(0.9))
                            } else if item.badges.isHdr {
                                BadgePill(text: "HDR", tint: .orange.opacity(0.9))
                            }
                        }
                        Spacer(minLength: 4)
                        if item.isWatched {
                            Image(systemName: "checkmark.circle.fill")
                                .font(.system(size: CinlumLayout.tv(15, 28), weight: .semibold))
                                .foregroundStyle(.white, accentColor)
                                .shadow(color: .black.opacity(0.5), radius: 3)
                        }
                        #if os(iOS)
                        if !item.isWatched, item.mediaType == .show, let count = item.leafCount,
                           count > (item.viewedLeafCount ?? 0) {
                            let remaining = count - (item.viewedLeafCount ?? 0)
                            Text(String(remaining))
                                .font(.caption2.bold().monospacedDigit()).foregroundStyle(.black)
                                .padding(.horizontal, 6).padding(.vertical, 3)
                                .background(accentColor, in: Capsule())
                                .environment(\.colorScheme, .dark)
                                .accessibilityLabel("\(remaining) unwatched episodes")
                        }
                        #endif
                    }
                    .lineLimit(1)
                    .padding(dimensions.width < 126 ? 5 : 8)
                    Spacer(minLength: 0)
                }
                .frame(width: dimensions.width, height: dimensions.height)

                #if !os(tvOS)
                // Hover Play overlay
                if isHighlighted {
                    ZStack {
                        Color.black.opacity(0.35)
                        if let playAction {
                            Button(action: playAction) {
                                Image(systemName: "play.fill")
                                    .font(.system(size: 19, weight: .bold))
                                    .foregroundStyle(.black)
                                    .frame(width: 46, height: 46)
                                    .background(.white, in: Circle())
                                    .shadow(color: .black.opacity(0.4), radius: 10)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .frame(width: dimensions.width, height: dimensions.height)
                    .transition(.opacity)
                }

                #endif

                // Bottom progress bar
                if progress > 0.01 {
                    ZStack(alignment: .leading) {
                        Capsule().fill(.white.opacity(0.28))
                        Capsule()
                            .fill(accentColor)
                            .frame(width: max(6, (dimensions.width - 16) * progress))
                    }
                    .frame(width: dimensions.width - 16, height: 3.5)
                    .padding(.horizontal, 8)
                    .padding(.bottom, 8)
                }
            }
            .frame(width: dimensions.width, height: dimensions.height)
            .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .strokeBorder(
                        isHighlighted ? accentColor : .white.opacity(0.08),
                        lineWidth: isHighlighted ? CinlumLayout.tv(2, 5) : 0.75
                    )
            )
            .shadow(
                color: .black.opacity(isHighlighted ? 0.5 : 0.25),
                radius: isHighlighted ? 14 : 6,
                y: isHighlighted ? 6 : 3
            )
            .scaleEffect(isHighlighted ? 1.03 : 1.0)
            .animation(.spring(response: 0.22, dampingFraction: 0.8), value: isHighlighted)

            VStack(alignment: .leading, spacing: 2) {
                Text(item.title)
                    .cinlumText(.poster)
                    .lineLimit(1)
                    .foregroundStyle(.primary)
                HStack(spacing: 4) {
                    if item.mediaType == .episode {
                        if let series = item.grandparentTitle { Text(series).lineLimit(1) }
                        if let number = item.episodeNumber {
                            Text(item.grandparentTitle == nil ? number : "· \(number)")
                                .monospacedDigit().fixedSize()
                        }
                    } else if let year = item.year {
                        Text(String(year))
                    } else if let sub = item.subtitle {
                        Text(sub).lineLimit(1)
                    }
                    if !item.alternateCopies.isEmpty {
                        Text("• \(item.alternateCopies.count + 1) copies")
                            .foregroundStyle(accentColor)
                    }
                }
                .cinlumText(.metadata)
                .foregroundStyle(.secondary)
            }
            .frame(width: dimensions.width, alignment: .leading)
        }
        .frame(width: dimensions.width)
    }

    var body: some View {
        Group {
            if style == .episodeRow { episodeRow } else { poster }
        }
        .contentShape(Rectangle())
        #if os(tvOS)
        .focusable()
        .focused($isFocused)
        .onPlayPauseCommand { (playAction ?? onTap)() }
        #else
        .onHover { hovering in isHovered = hovering }
        #endif
        #if os(iOS)
        .gesture(LongPressGesture().exclusively(before: TapGesture()).onEnded { result in
            switch result {
            case .first: showActions = true
            case .second: selectCard()
            }
        })
        .accessibilityAction { selectCard() }
        .accessibilityAction(named: "More actions") { showActions = true }
        .sheet(isPresented: $showActions, onDismiss: {
            let action = afterDismiss
            afterDismiss = nil
            action?()
        }) {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(item.title).cinlumText(.section).lineLimit(2)
                        Text(item.serverName).cinlumText(.metadata).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button { showActions = false } label: {
                        Image(systemName: "xmark").frame(width: 44, height: 44)
                    }.accessibilityLabel("Close")
                }.padding(.vertical, 12)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) { cardActions }
                        .buttonStyle(CardActionStyle())
                }
            }
            .padding(.horizontal, CinlumLayout.inset)
            .presentationBackground(CinlumTheme.surface(for: appState.settings.themeMode))
            .presentationCornerRadius(14)
            .presentationDetents([.medium, .large])
        }
        #else
        .onTapGesture(perform: selectCard)
        .contextMenu { cardActions }
        #endif
        .sheet(isPresented: $showLink) {
            DeepLinkQRSheet(title: item.title, link: appState.engine.buildItemDeepLink(
                serverId: item.serverId, itemId: item.id, profile: appState.activeProfile?.name))
        }
    }

    private func selectCard() {
        if let playAction, playSelectedVideo(kind: item.mediaType, enabled: appState.settings.playOnVideoSelect) {
            playAction()
        } else {
            onTap()
        }
    }

    private func cardAction(_ title: String, systemImage: String, action: @escaping () -> Void) -> some View {
        Button(title, systemImage: systemImage) {
            #if os(iOS)
            afterDismiss = action
            showActions = false
            #else
            action()
            #endif
        }
    }

    @ViewBuilder private var cardActions: some View {
        if let playAction {
            cardAction(item.viewOffsetMs > 0 ? "Resume" : "Play", systemImage: "play.fill", action: playAction)
        }
        cardAction(item.mediaType == .folder ? "Open Folder" : "Show details", systemImage: "info.circle", action: onTap)
        if item.mediaType == .track && appState.musicPlayer.currentTrack != nil {
            cardAction("Play Next", systemImage: "text.insert") { appState.musicPlayer.playNext(item) }
            cardAction("Add to Queue", systemImage: "text.append") { appState.musicPlayer.addToQueue(item) }
        }
        Divider()
        if [.movie, .show, .season, .episode, .clip].contains(item.mediaType) {
            cardAction("Mark as Watched", systemImage: "checkmark.circle") { markWatched(true) }
            cardAction("Mark as Unwatched", systemImage: "eye.slash") { markWatched(false) }
        }
        if item.serverType != .plex {
            let favorite = appState.isFavorite(item)
            cardAction(favorite ? "Remove from Favorites" : "Add to Favorites",
                   systemImage: favorite ? "heart.slash" : "heart") { appState.toggleFavorite(item) }
        }
        if let key = item.plexDiscoverKey, appState.servers.contains(where: { $0.serverType == .plex }) {
            cardAction("Add to Watchlist", systemImage: "bookmark") { appState.addToWatchlist(key) }
        }
        if [.movie, .episode, .track, .album, .clip].contains(item.mediaType) {
            cardAction("Download for Offline", systemImage: "arrow.down.circle") {
                guard let action = appState.mediaAction(for: item) else { return }
                Task { await appState.enqueue(item, action: action) }
            }
        }
        #if os(iOS)
        ShareLink(item: appState.engine.buildItemDeepLink(serverId: item.serverId, itemId: item.id,
                                                           profile: appState.activeProfile?.name))
        cardAction("Show Link & QR", systemImage: "qrcode") { showLink = true }
        #endif
        if PlatformPasteboard.isSupported {
            Divider()
            cardAction("Copy cinlum:// Link", systemImage: "link") {
                let link = appState.engine.buildItemDeepLink(serverId: item.serverId, itemId: item.id, profile: appState.activeProfile?.name)
                PlatformPasteboard.copy(link)
            }
        } else {
            cardAction("Show Link & QR", systemImage: "qrcode") { showLink = true }
        }
    }

    private func markWatched(_ watched: Bool) {
        guard let action = appState.mediaAction(for: item) else { return }
        let change = appState.setWatched(watched, for: item, action: action)
        Task { [item, onWatchedChanged] in
            guard await change.value, action.revision == appState.profileRevision else { return }
            var updated = item
            updated.isWatched = watched
            onWatchedChanged?(updated)
            await appState.refreshAll(afterWrite: true)
        }
    }

    @ViewBuilder
    private var artworkView: some View {
        let urlStr = style == .landscape ? (item.artUrl ?? item.thumbUrl) : (item.thumbUrl ?? (style == .episodeRow ? item.artUrl : nil))
        if let urlStr, let url = URL(string: urlStr) {
            AsyncImage(url: url) { phase in
                switch phase {
                case .success(let img):
                    img.resizable().aspectRatio(contentMode: .fill)
                default:
                    placeholderView
                }
            }
        } else {
            placeholderView
        }
    }

    private var placeholderView: some View {
        ZStack {
            LinearGradient(
                colors: [Color(white: 0.16), Color(white: 0.09)],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            )
            Image(systemName: iconForType(item.mediaType))
                .font(.system(size: 28, weight: .light))
                .foregroundStyle(.white.opacity(0.35))
        }
    }

    private func iconForType(_ type: MediaType) -> String {
        switch type {
        case .movie: return "film"
        case .show, .season, .episode: return "tv"
        case .artist, .album, .track: return "music.note"
        case .folder: return "folder"
        case .collection: return "rectangle.stack"
        case .playlist: return "list.bullet"
        default: return "play.rectangle"
        }
    }
}

struct BadgePill: View {
    let text: String
    var tint: Color = .black.opacity(0.65)

    var body: some View {
        Text(text)
            .font(.system(size: CinlumLayout.tv(9.5, 18), weight: .bold, design: .rounded))
            .foregroundStyle(.white)
            .padding(.horizontal, 6)
            .padding(.vertical, 2.5)
            #if os(tvOS) || os(iOS)
            .background { Capsule().fill(tint).overlay(Capsule().fill(.black.opacity(0.52))) }
            #else
            .background(tint, in: Capsule())
            #endif
    }
}

#if os(iOS)
private struct CardActionStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .labelStyle(.titleAndIcon)
            .font(.subheadline.weight(.medium))
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .contentShape(Rectangle())
            .background(configuration.isPressed ? Color.primary.opacity(0.08) : .clear)
    }
}
#endif
