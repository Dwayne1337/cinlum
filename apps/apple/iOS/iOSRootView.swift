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
    private var libraryPath: Binding<[SidebarDestination]> {
        Binding(get: { appState.selection?.libraryPath ?? [] }, set: { path in
            guard selectedTab.wrappedValue == .playlists else { return }
            appState.selection = path.last ?? .playlists
        })
    }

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
        .modifier(ServerSetupPresentation(isPresented: $appState.showAddServerSheet))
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

                NavigationStack(path: libraryPath) {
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

            MusicMiniPlayerView(music: appState.musicPlayer)
                .padding(.bottom, 72)
        }
    }

    private var sidebarTitle: some View {
        Text("Cinlum").font(.title2.bold()).fixedSize().accessibilityAddTraits(.isHeader)
    }

    private var iPadSplitView: some View {
        VStack(spacing: 0) {
            NavigationSplitView {
                List(selection: $appState.selection) {
                    Section {
                        ForEach(appState.orderedShortcuts(SidebarShortcut.main).filter { appState.sidebarVisible($0.id) }) { shortcut in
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
                        ForEach(appState.orderedShortcuts(SidebarShortcut.more).filter { appState.sidebarVisible($0.id) }) { shortcut in
                            Label(shortcut.title, systemImage: shortcut.icon).tag(shortcut.destination)
                        }
                        Label("Settings", systemImage: "gearshape").tag(SidebarDestination.settings)
                    }
                }
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    if #available(iOS 26, *) {
                        ToolbarItem(placement: .topBarLeading) { sidebarTitle }
                            .sharedBackgroundVisibility(.hidden)
                    } else {
                        ToolbarItem(placement: .topBarLeading) { sidebarTitle }
                    }
                }
                .contentMargins(.top, 0, for: .scrollContent)
                .scrollContentBackground(.hidden)
                .safeAreaInset(edge: .bottom) {
                    Button { appState.showProfileSwitcher = true } label: {
                        Label(appState.activeProfile?.name ?? "Default", systemImage: "person.crop.circle")
                            .lineLimit(1)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding()
                    }
                    .foregroundStyle(.primary)
                }
                .background(CinlumTheme.sidebar.ignoresSafeArea())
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
                    case .playlists: iPadPlaylistsView()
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

private struct ServerSetupPresentation: ViewModifier {
    @Binding var isPresented: Bool

    func body(content: Content) -> some View {
        if UIDevice.current.userInterfaceIdiom == .phone {
            content.fullScreenCover(isPresented: $isPresented) {
                NavigationStack { AddServerSheet() }
            }
        } else {
            content.sheet(isPresented: $isPresented) {
                NavigationStack { AddServerSheet() }
            }
        }
    }
}

private struct iOSLibrariesIndexView: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.horizontalSizeClass) private var sizeClass

    @ViewBuilder
    private func destination<Label: View>(_ value: SidebarDestination, @ViewBuilder label: () -> Label) -> some View {
        if sizeClass == .regular {
            Button { appState.selection = value } label: { label() }
        } else {
            NavigationLink(value: value, label: label)
        }
    }

    var body: some View {
        List {
            if !appState.libraries.isEmpty && appState.visibleLibraries.isEmpty {
                ContentUnavailableView("Libraries Hidden", systemImage: "eye.slash", description: Text("Show libraries in Settings → Layout → Sidebar."))
            } else if appState.libraries.isEmpty {
                ContentUnavailableView("No Libraries", systemImage: "server.rack", description: Text("Connect a Plex, Jellyfin, or Emby server to browse your libraries."))
            } else {
                ForEach(appState.visibleLibraries, id: \.scopedID) { lib in
                    destination(.library(lib.scopedID)) {
                        LibraryLabel(library: lib)
                    }
                }
            }
            let shortcuts = appState.orderedShortcuts(SidebarShortcut.compact).filter { appState.sidebarVisible($0.id) }
            if !shortcuts.isEmpty {
                Section("Media & Social") {
                    ForEach(shortcuts) { shortcut in
                        destination(shortcut.destination) {
                            Label(shortcut.title, systemImage: shortcut.icon)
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

private struct iPadPlaylistsView: View {
    @EnvironmentObject private var appState: AppState
    @State private var items: [MediaItem]?
    @State private var failure: String?
    @State private var request = UUID()

    var body: some View {
        List(items ?? [], id: \.scopedID) { item in
            NavigationLink {
                MediaDetailView(serverId: item.serverId, itemId: item.id, previewItem: item)
            } label: {
                Label {
                    VStack(alignment: .leading) {
                        Text(item.title)
                        Text(item.serverName).font(.subheadline).foregroundStyle(.secondary)
                    }
                } icon: { Image(systemName: "music.note.list") }
            }
        }
        .overlay {
            if let failure {
                ContentUnavailableView {
                    Label("Couldn’t Load Playlists", systemImage: "wifi.exclamationmark")
                } description: {
                    Text(failure)
                } actions: {
                    Button("Retry") { Task { await load() } }
                }
            } else if items == nil {
                ProgressView()
            } else if items?.isEmpty == true {
                ContentUnavailableView("No Playlists", systemImage: "music.note.list",
                    description: Text("Playlists from your connected Plex servers appear here."))
            }
        }
        .navigationTitle("Playlists")
        .task(id: appState.profileRevision) { await load() }
        .refreshable { await load() }
    }

    private func load() async {
        let id = UUID()
        request = id
        failure = nil
        do {
            let playlists = try await appState.engine.getPlaylists()
            guard !Task.isCancelled, id == request else { return }
            items = playlists
        } catch {
            guard !Task.isCancelled, id == request else { return }
            items = nil
            failure = error.userFacingMessage
        }
    }
}
