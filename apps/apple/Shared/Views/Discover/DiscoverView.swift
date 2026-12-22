import SwiftUI

struct HomeView: View {
    var body: some View { MediaFeedView(page: .home) }
}

struct DiscoverView: View {
    var body: some View { MediaFeedView(page: .discover) }
}

private enum FeedPage {
    case home, discover
    var title: String { self == .home ? "Home" : "From Your Servers" }
}

private struct MediaFeedView: View {
    let page: FeedPage
    private var isHome: Bool { page == .home }

    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    @Environment(\.usesSceneBackdrop) private var usesSceneBackdrop
    @State private var selectedItem: MediaItem?
    @State private var showHomeCustomization = false

    private var availableHubs: [Hub] { isHome ? appState.orderedHomeHubs : appState.discoveryHubs }
    private var visibleHubs: [Hub] { isHome ? appState.visibleHomeHubs : appState.discoveryHubs }
    #if os(iOS)
    @Environment(\.verticalSizeClass) private var heightClass
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var refreshingHome = false

    @MainActor private func refreshFeed() async {
        guard !appState.isLoadingDiscover else { return }
        refreshingHome = isHome && !visibleHubs.isEmpty
        defer { refreshingHome = false }
        await appState.refreshAll()
    }
    #else
    private var showsFeatured: Bool { !isHome || appState.homeFeaturedVisible }
    private var heroItem: MediaItem? { isHome ? appState.homeFeaturedItem : appState.discoveryFeaturedItem }
    #endif

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                #if !os(iOS)
                if !showsFeatured || heroItem == nil {
                    HStack {
                        Text(page.title).cinlumText(.page)
                        Spacer()
                        homeControls
                    }
                    .padding(.horizontal, CinlumLayout.inset).padding(.top, 28)
                }
                #endif
                if !appState.serverErrors.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(appState.servers.filter { appState.serverErrors[$0.id] != nil }) { server in
                            HStack(spacing: 10) {
                                Image(systemName: server.isOnline ? "exclamationmark.triangle" : "wifi.slash").foregroundStyle(.orange)
                                VStack(alignment: .leading, spacing: 3) {
                                    Text("\(server.name) · \(appState.serverStatus(server))").font(.subheadline.weight(.semibold))
                                    Text(appState.serverErrors[server.id] ?? "").font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button("Retry") { Task { await appState.refreshAll() } }
                                    .disabled(appState.isLoadingDiscover)
                            }
                        }
                    }
                    .padding(16)
                    .background(.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 12))
                    .padding(.horizontal, CinlumLayout.inset).padding(.top, 22)
                }
                if appState.servers.isEmpty {
                    emptyServersCard
                } else if appState.isLoadingDiscover && availableHubs.isEmpty {
                    ProgressView(isHome ? "Loading your home..." : "Loading recommendations...")
                        .frame(maxWidth: .infinity, minHeight: 360)
                } else if availableHubs.isEmpty {
                    VStack(spacing: 14) {
                        Image(systemName: appState.serverErrors.isEmpty ? (isHome ? "house" : "sparkles.tv") : "wifi.exclamationmark")
                            .font(.system(size: 42))
                            .foregroundStyle(.secondary)
                        Text(appState.serverErrors.isEmpty ? (isHome ? "No Home Sections Yet" : "No Recommendations Yet") : "Server Unreachable")
                            .font(.title3.bold())
                        Text(appState.serverErrors.isEmpty
                            ? (isHome ? "Continue watching and recently added items from your libraries will appear here." : "Recommendations and themed collections from your connected servers will appear here.")
                            : "Check that your server is reachable, then try refreshing.")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: CinlumLayout.tv(420, 900))
                        Button {
                            Task { await appState.refreshAll() }
                        } label: {
                            Label(appState.serverErrors.isEmpty ? "Refresh" : "Retry Connection", systemImage: "arrow.clockwise")
                        }
                        .cinlumProminent()
                        .cinlumControlTint(CinlumTheme.accent(from: appState.settings.accentHex))
                    }
                    .frame(maxWidth: .infinity, minHeight: 420)
                } else {
                    #if os(iOS)
                    if !isHome {
                        MobileSpotlight(items: visibleHubs.spotlightItems) { selectedItem = $0 }
                            .padding(.horizontal, CinlumLayout.inset)
                    }
                    #else
                    if showsFeatured, let hero = heroItem {
                        heroSpotlight(hero)
                    }
                    #endif

                    if isHome && visibleHubs.isEmpty {
                        VStack(spacing: 12) {
                            Image(systemName: "house").font(.system(size: 36)).foregroundStyle(.secondary)
                            Text("Your Home, Your Way").font(.title3.bold())
                            Text("Choose which sections you want to see.").foregroundStyle(.secondary)
                            Button("Customize Home Screen…") { showHomeCustomization = true }
                                .cinlumProminent()
                        }.frame(maxWidth: .infinity, minHeight: 320)
                    }

                    ForEach(visibleHubs, id: \.id) { hub in
                        VStack(alignment: .leading, spacing: 12) {
                            HStack {
                                #if os(iOS)
                                if let library = appState.recentLibrary(hub) {
                                    LibraryLabel(library: library, recent: true)
                                } else {
                                    Text(hub.title).cinlumText(.section)
                                }
                                #else
                                Text(appState.homeTitle(hub))
                                    .cinlumText(.section)
                                #endif
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, CinlumLayout.inset)
                            .contentShape(Rectangle())
                            .contextMenu {
                                if isHome {
                                    Button("Hide from Home Screen", systemImage: "eye.slash") { appState.setHomeSectionVisible(hub.id, visible: false) }
                                    Button("Customize Home Screen…", systemImage: "slider.horizontal.3") { showHomeCustomization = true }
                                }
                            }

                            ScrollView(.horizontal, showsIndicators: false) {
                                LazyHStack(spacing: CinlumLayout.tv(16, 36)) {
                                    if hub.items.isEmpty {
                                        Text("No recent items available in this library.")
                                            .font(.subheadline).foregroundStyle(.secondary)
                                            .padding(.vertical, 24)
                                    }
                                    let isLandscape = hub.hubKey.contains("continue") || hub.hubKey.contains("next")
                                    ForEach(hub.items, id: \.scopedID) { item in
                                        MediaCardView(
                                            item: item,
                                            style: isLandscape ? .landscape : .poster,
                                            onTap: { selectedItem = item },
                                            onPlay: { Task { await appState.playMedia(item, scene: scene) } }
                                        )
                                    }
                                }
                                .padding(.horizontal, CinlumLayout.inset)
                                .padding(.vertical, CinlumLayout.tv(6, 18))
                            }
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, appState.servers.isEmpty ? 0 : 40)
            #if os(iOS)
            // Only animate the pull gesture's effects, never incoming rows or background syncs.
            .animation(reduceMotion ? nil : (refreshingHome ? .easeOut(duration: 0.16) : .smooth(duration: 0.32))) { feed in
                feed.offset(y: refreshingHome && !reduceMotion ? 5 : 0)
                    .opacity(refreshingHome && !reduceMotion ? 0.92 : 1)
            }
            #endif
            .blendedScrollbars()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(usesSceneBackdrop ? Color.clear : CinlumTheme.background(for: appState.settings.themeMode))
        #if os(iOS)
        .modifier(WelcomeAlignment(empty: appState.servers.isEmpty))
        .navigationTitle(page.title)
        .refreshable { await refreshFeed() }
        .preference(key: HomeRefreshPreference.self, value: refreshingHome)
        #elseif os(macOS)
        .ignoresSafeArea(edges: .top)
        #endif
        .navigationDestination(item: $selectedItem) { item in
            MediaDetailView(serverId: item.serverId, itemId: item.id, previewItem: item)
        }
        .sheet(isPresented: $showHomeCustomization) {
            #if os(iOS)
            NavigationStack {
                MobileLayoutSettings(home: true)
                    .toolbar { Button("Done") { showHomeCustomization = false } }
            }
            #else
            HomeCustomizationView()
            #endif
        }
        #if os(macOS)
        .sheet(item: $appState.copyPickerItem) { item in
            CopyPickerSheet(item: item)
        }
        #endif
    }

    #if !os(iOS)
    private var homeControls: some View {
        HStack(spacing: CinlumLayout.tv(6, 24)) {
            if isHome {
                Button { showHomeCustomization = true } label: {
                    Image(systemName: "slider.horizontal.3")
                        .font(.system(size: CinlumLayout.tv(13, 28), weight: .semibold)).frame(width: CinlumLayout.tv(34, 62), height: CinlumLayout.tv(34, 62))
                }
                .help("Customize Home Screen").accessibilityLabel("Customize Home Screen")
            }
            Button { Task { await appState.refreshAll() } } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: CinlumLayout.tv(13, 28), weight: .semibold)).frame(width: CinlumLayout.tv(34, 62), height: CinlumLayout.tv(34, 62))
            }
            .help("Refresh \(page.title)").accessibilityLabel("Refresh \(page.title)")
            .disabled(appState.isLoadingDiscover)
        }
        #if os(tvOS)
        .buttonStyle(.bordered)
        .background(.black.opacity(0.55), in: Capsule())
        #else
        .buttonStyle(.plain)
        .foregroundStyle(showsFeatured && heroItem != nil ? Color.white.opacity(0.9) : .primary)
        #endif
    }

    private var heroHeight: CGFloat {
        CinlumLayout.tv(500, 610)
    }

    private func heroSpotlight(_ item: MediaItem) -> some View {
        ZStack(alignment: .bottomLeading) {
            if !usesSceneBackdrop {
            GeometryReader { geo in
                if let art = item.artUrl ?? item.thumbUrl, let url = URL(string: art) {
                    AsyncImage(url: url) { phase in
                        if case .success(let img) = phase {
                            img.resizable()
                                .aspectRatio(contentMode: .fill)
                                .frame(width: geo.size.width, height: geo.size.height)
                                .clipped()
                        } else {
                            Color(white: 0.09)
                        }
                    }
                } else {
                    LinearGradient(colors: [Color(white: 0.14), Color(white: 0.06)], startPoint: .topLeading, endPoint: .bottomTrailing)
                }
            }
            .frame(height: heroHeight)
            .clipped()

            let shade: [Color] = [.black.opacity(0.25), .clear, CinlumTheme.background(for: appState.settings.themeMode).opacity(0.65), CinlumTheme.background(for: appState.settings.themeMode)]
            LinearGradient(
                colors: shade,
                startPoint: .top,
                endPoint: .bottom
            )

            }

            #if os(tvOS)
            TVArtworkShade()
            #endif

            // Floating translucent reload button in top-right corner of banner
            VStack {
                HStack {
                    Spacer()
                    homeControls
                    .padding(.top, 18)
                    .padding(.trailing, 24)
                }
                Spacer()
            }

            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: CinlumLayout.tv(6, 24)) {
                    if let res = item.badges.resolution { BadgePill(text: res) }
                    if item.badges.isDolbyVision { BadgePill(text: "Dolby Vision", tint: .indigo) }
                    else if item.badges.isHdr { BadgePill(text: "HDR", tint: .orange) }
                    if item.badges.isAtmos { BadgePill(text: "Atmos", tint: .blue) }
                    BadgePill(text: item.serverName, tint: .white.opacity(0.18)).lineLimit(1)
                }

                Text(item.title)
                    .font(.system(size: CinlumLayout.tv(40, 64), weight: .heavy, design: .rounded))
                    .foregroundStyle(.white)
                    .shadow(radius: 8)

                if let context = item.episodeContext {
                    Text(context).font(.system(size: CinlumLayout.tv(15, 30), weight: .medium)).foregroundStyle(.white.opacity(0.88))
                }

                if let summary = item.summary, !summary.isEmpty {
                    Text(summary)
                        .font(.system(size: CinlumLayout.tv(14, 28)))
                        .foregroundStyle(.white.opacity(0.88))
                        .lineLimit(3)
                        .frame(maxWidth: CinlumLayout.tv(660, 1100), alignment: .leading)
                }

                HStack(spacing: CinlumLayout.tv(12, 36)) {
                    Button {
                        Task { await appState.playMedia(item, scene: scene) }
                    } label: {
                        Label(item.viewOffsetMs > 0 ? "Resume" : "Play", systemImage: "play.fill")
                            .font(.system(size: CinlumLayout.tv(14, 28), weight: .bold))
                            #if !os(tvOS)
                            .foregroundStyle(.black)
                            .padding(.horizontal, 24)
                            .padding(.vertical, 11)
                            .background(.white, in: Capsule())
                            #endif
                    }

                    Button {
                        selectedItem = item
                    } label: {
                        Label("Details", systemImage: "info.circle")
                            .font(.system(size: CinlumLayout.tv(14, 28), weight: .semibold))
                            #if !os(tvOS)
                            .foregroundStyle(.white)
                            .padding(.horizontal, 20)
                            .padding(.vertical, 11)
                            .background(Color(white: 0.12), in: RoundedRectangle(cornerRadius: 8))
                            #endif
                    }
                }
                #if os(tvOS)
                .buttonStyle(.bordered)
                #else
                .buttonStyle(.plain)
                #endif
                .padding(.top, CinlumLayout.tv(6, 20))
            }
            .padding(32)
        }
        .frame(maxWidth: .infinity)
        .frame(height: heroHeight)
        .clipped()
    }

    #endif

    private var emptyServersCard: some View {
        #if os(iOS)
        let compact = heightClass == .compact
        #else
        let compact = false
        #endif
        return VStack(spacing: compact ? 8 : 16) {
            #if os(iOS)
            Image("CinlumMark").resizable().scaledToFit()
                .frame(width: compact ? 38 : 80, height: compact ? 38 : 80)
                .accessibilityLabel("Cinlum")
            Text("Welcome to Cinlum").cinlumText(.page)
            #else
            Image(systemName: "play.tv.fill")
                .font(.system(size: 54))
                .foregroundStyle(CinlumTheme.accent(from: appState.settings.accentHex))
            Text("Welcome to Cinlum")
                .font(.system(size: CinlumLayout.tv(28, 54), weight: .bold, design: .rounded))
            #endif
            Text("Connect Plex, Jellyfin, or Emby to start watching your library.")
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: compact ? 480 : CinlumLayout.tv(340, 920))
            Button {
                appState.showAddServerSheet = true
            } label: {
                #if os(iOS)
                Label("Add server", systemImage: "plus").font(.headline)
                #else
                Label("Connect a Media Server", systemImage: "plus.circle.fill")
                    .font(.headline)
                    .multilineTextAlignment(.center)
                #endif
            }
            .cinlumProminent()
            .cinlumControlTint(CinlumTheme.accent(from: appState.settings.accentHex))
        }
        #if os(iOS)
        .frame(maxWidth: .infinity)
        #else
        .frame(maxWidth: .infinity, minHeight: 500)
        #endif
        .padding()
    }
}

#if os(iOS)
private struct WelcomeAlignment: ViewModifier {
    let empty: Bool

    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18, *) {
            content.defaultScrollAnchor(empty ? .center : .top, for: .alignment)
        } else {
            content.defaultScrollAnchor(empty ? .center : .top)
        }
    }
}
#endif

struct CopyPickerSheet: View {
    let item: MediaItem
    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Choose Copy to Play").font(.title3.bold())
            Text(item.title).foregroundStyle(.secondary)
            List {
                Button {
                    dismiss()
                    Task { await appState.launchPlayback(serverId: item.serverId, itemId: item.id, item: item, scene: scene) }
                } label: {
                    HStack {
                        VStack(alignment: .leading) {
                            if let library = item.libraryTitle { Text(library).fontWeight(.semibold) }
                            Text(appState.sourceName(item.serverId, fallback: item.serverName)).font(.subheadline)
                        }
                        Spacer()
                        if let res = item.badges.resolution { BadgePill(text: res) }
                    }
                }
                .buttonStyle(.plain)

                ForEach(item.alternateCopies, id: \.scopedID) { copy in
                    Button {
                        dismiss()
                        Task { await appState.launchPlayback(serverId: copy.serverId, itemId: copy.itemId, scene: scene) }
                    } label: {
                        HStack {
                            VStack(alignment: .leading) {
                                if let library = copy.libraryTitle { Text(library).fontWeight(.semibold) }
                                Text(appState.sourceName(copy.serverId, fallback: copy.serverName)).font(.subheadline)
                            }
                            Spacer()
                            if let res = copy.resolution { BadgePill(text: res) }
                        }
                    }
                    .buttonStyle(.plain)
                }
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
            }
        }
        .padding()
        .cinlumSheetSize(width: CinlumLayout.tv(400, 1020), height: CinlumLayout.tv(280, 660))
    }
}
