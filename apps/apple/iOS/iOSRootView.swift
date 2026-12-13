import SwiftUI

// SwiftUI keeps this object for the lifetime of the WindowGroup child,
// including while a full-screen player covers the root content.
private final class PlaybackWindow: ObservableObject {
    let id = UUID()
    weak var state: AppState?

    deinit {
        let scene = id
        Task { @MainActor [weak state] in state?.disconnectScene(scene) }
    }
}

struct iOSRootView: View {
    @StateObject private var window = PlaybackWindow()
    @EnvironmentObject private var appState: AppState
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @State private var libraryPath: [SidebarDestination] = []

    private var selectedTab: Binding<SidebarDestination> {
        Binding(get: {
            switch appState.selection ?? .home {
            case .home, .discover, .search, .settings: return appState.selection ?? .home
            default: return .playlists
            }
        }, set: { appState.selection = $0 })
    }

    var body: some View {
        Group {
            if horizontalSizeClass == .regular {
                iPadSplitView
            } else {
                iPhoneTabView
            }
        }
        .id(appState.homeRevision)
        .fullScreenCover(isPresented: Binding(
            get: { appState.playbackScenes.owns(window.id) && appState.activeVideoSession != nil },
            set: { if !$0 && appState.playbackScenes.owns(window.id) { appState.closeVideoPlayer() } }
        )) {
            if appState.playbackScenes.owns(window.id), let item = appState.activeVideoItem, let session = appState.activeVideoSession, let reporter = appState.videoReporter {
                VideoPlayerOverlayView(item: item, session: session, detail: appState.activeVideoDetail, reporter: reporter, videoID: appState.videoID)
                    .id(appState.videoID)
                    .preferredColorScheme(.dark)
            }
        }
        .preferredColorScheme(CinlumTheme.colorScheme(for: appState.settings.themeMode))
        .sheet(isPresented: $appState.showAddServerSheet) {
            NavigationStack {
                AddServerSheet()
            }
        }
        .sheet(item: Binding(
            get: { appState.copyPickerScene == window.id ? appState.copyPickerItem : nil },
            set: { if appState.copyPickerScene == window.id { appState.copyPickerItem = $0 } }
        )) { item in CopyPickerSheet(item: item) }
        .sheet(isPresented: $appState.showProfileSwitcher) {
            NavigationStack {
                ProfileSwitcherSheet()
            }
        }
        .tint(CinlumTheme.accent(from: appState.settings.accentHex))
        .alert("Error", isPresented: Binding(
            get: { appState.errorBanner != nil },
            set: { if !$0 { appState.errorBanner = nil } }
        )) {
            Button("OK", role: .cancel) { appState.errorBanner = nil }
        } message: {
            Text(appState.errorBanner ?? "")
        }
        .environment(\.playbackScene, window.id)
        .onAppear { attachWindow() }
        .onOpenURL { url in
            attachWindow()
            appState.handleDeepLink(url, scene: window.id)
        }
    }

    private func attachWindow() {
        window.state = appState
        appState.connectScene(window.id)
    }

    private var iPhoneTabView: some View {
        ZStack(alignment: .bottom) {
            TabView(selection: selectedTab) {
                NavigationStack {
                    HomeView()
                        .toolbar {
                            ToolbarItem(placement: .topBarTrailing) {
                                Button { appState.showProfileSwitcher = true } label: {
                                    Image(systemName: "person.crop.circle")
                                        .accessibilityLabel("Cinlum profiles")
                                }
                            }
                        }
                }
                .tabItem { Label("Home", systemImage: "house.fill") }
                .tag(SidebarDestination.home)

                NavigationStack(path: $libraryPath) {
                    iOSLibrariesIndexView()
                        .navigationDestination(for: SidebarDestination.self) { destination in
                            switch destination {
                            case .liveTV: LiveTVView()
                            case .downloads: DownloadsView()
                            case .watchTogether: WatchTogetherView()
                            case .explore: ExploreView()
                            case .library(let key):
                                if let library = appState.libraries.first(where: { $0.scopedID == key }) {
                                    LibraryView(section: library)
                                }
                            default: EmptyView()
                            }
                        }
                }
                .tabItem { Label("Libraries", systemImage: "rectangle.stack.fill") }
                .tag(SidebarDestination.playlists)

                NavigationStack {
                    DiscoverView()
                }
                .tabItem { Label("Discover", systemImage: "sparkles.tv") }
                .tag(SidebarDestination.discover)

                NavigationStack {
                    SearchView()
                        .navigationTitle("Search")
                }
                .tabItem { Label("Search", systemImage: "magnifyingglass") }
                .tag(SidebarDestination.search)

                NavigationStack {
                    SettingsView()
                }
                .tabItem { Label("Settings", systemImage: "gearshape.fill") }
                .tag(SidebarDestination.settings)
            }

            .onChange(of: appState.selection, initial: true) { _, destination in
                switch destination {
                case .liveTV, .downloads, .watchTogether, .explore, .library:
                    libraryPath = destination.map { [$0] } ?? []
                default: libraryPath = []
                }
            }
            .onChange(of: libraryPath) { _, path in
                if path.isEmpty && selectedTab.wrappedValue == .playlists { appState.selection = .playlists }
            }
            MusicMiniPlayerView(music: appState.musicPlayer)
                .padding(.bottom, 72)
        }
    }

    private var iPadSplitView: some View {
        VStack(spacing: 0) {
            NavigationSplitView {
                List(selection: $appState.selection) {
                    Section {
                        ForEach(SidebarShortcut.main.filter { appState.sidebarVisible($0.id) }) { shortcut in
                            Label(shortcut.title, systemImage: shortcut.icon).tag(shortcut.destination)
                        }
                    }
                    if !appState.libraries.isEmpty {
                        Section("Libraries") {
                            ForEach(appState.visibleLibraries, id: \.scopedID) { lib in
                                LibraryLabel(library: lib)
                                    .tag(SidebarDestination.library("\(lib.serverId)::\(lib.id)"))
                            }
                        }
                    }
                    Section("More") {
                        ForEach(SidebarShortcut.more.filter { appState.sidebarVisible($0.id) }) { shortcut in
                            Label(shortcut.title, systemImage: shortcut.icon).tag(shortcut.destination)
                        }
                        Label("Settings", systemImage: "gearshape").tag(SidebarDestination.settings)
                    }
                }
                .navigationTitle("Cinlum")
                .safeAreaInset(edge: .bottom) {
                    Button { appState.showProfileSwitcher = true } label: {
                        Label(appState.activeProfile?.name ?? "Default", systemImage: "person.crop.circle")
                            .lineLimit(1)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding()
                    }
                    .background(.bar)
                }
            } detail: {
                NavigationStack {
                    switch appState.selection ?? .home {
                    case .home: HomeView()
                    case .discover: DiscoverView()
                    case .explore: ExploreView()
                    case .search: SearchView()
                    case .library(let key):
                        if let lib = appState.libraries.first(where: { "\($0.serverId)::\($0.id)" == key }) {
                            LibraryView(section: lib).id(lib.scopedID)
                        } else {
                            HomeView()
                        }
                    case .playlists: iOSLibrariesIndexView()
                    case .liveTV: LiveTVView()
                    case .downloads: DownloadsView()
                    case .watchTogether: WatchTogetherView()
                    case .settings: SettingsView()
                    }
                }
            }
            MusicMiniPlayerView(music: appState.musicPlayer)
        }
    }
}

private struct iOSLibrariesIndexView: View {
    @EnvironmentObject private var appState: AppState

    var body: some View {
        List {
            if !appState.libraries.isEmpty && appState.visibleLibraries.isEmpty {
                ContentUnavailableView("Libraries Hidden", systemImage: "eye.slash", description: Text("Show libraries in Settings → Navigation."))
            } else if appState.libraries.isEmpty {
                ContentUnavailableView("No Libraries", systemImage: "server.rack", description: Text("Connect a Plex, Jellyfin, or Emby server to browse your libraries."))
            } else {
                ForEach(appState.visibleLibraries, id: \.scopedID) { lib in
                    NavigationLink {
                        LibraryView(section: lib).id(lib.scopedID)
                    } label: {
                        LibraryLabel(library: lib)
                    }
                }
            }
            if ["explore", "liveTV", "downloads", "watchTogether"].contains(where: appState.sidebarVisible) {
                Section("Media & Social") {
                    if appState.sidebarVisible("explore") {
                        NavigationLink { ExploreView() } label: {
                            Label("Explore & Requests", systemImage: "safari")
                        }
                    }
                    if appState.sidebarVisible("liveTV") {
                        NavigationLink { LiveTVView() } label: {
                            Label("Live TV & DVR", systemImage: "tv.and.mediabox")
                        }
                    }
                    if appState.sidebarVisible("downloads") {
                        NavigationLink { DownloadsView() } label: {
                            Label("Downloads & Offline", systemImage: "arrow.down.circle")
                        }
                    }
                    if appState.sidebarVisible("watchTogether") {
                        NavigationLink { WatchTogetherView() } label: {
                            Label("Watch Together", systemImage: "person.2.wave.2")
                        }
                    }
                }
            }
        }
        .navigationTitle("Libraries")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button { appState.showAddServerSheet = true } label: {
                    Image(systemName: "plus")
                }
            }
        }
    }
}
