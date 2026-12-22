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
    @State private var minimized = false
    @State private var tabsCondensed = false
    @State private var bottomBarHeight: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    private var compactTabs: Bool { tabsCondensed && !voiceOver }
    private var split: Bool { UIDevice.current.userInterfaceIdiom == .pad && horizontalSizeClass == .regular }

    private var thumbnailSize: CGSize {
        heightClass == .compact ? CGSize(width: 176, height: 99) : CGSize(width: 224, height: 126)
    }

    private var videoClearance: CGFloat? {
        guard minimized, appState.activeVideoSession != nil,
              appState.playbackScenes.owns(window.id) else { return nil }
        return thumbnailSize.height + 20
    }

    @StateObject private var window = PlaybackWindow()
    @EnvironmentObject private var appState: AppState
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    private var libraryPath: Binding<[SidebarDestination]> {
        Binding(get: { appState.selection?.libraryPath ?? [] }, set: { path in
            guard selectedTab.wrappedValue == .libraries else { return }
            appState.selection = path.last ?? .libraries
        })
    }

    private var selectedTab: Binding<SidebarDestination> {
        Binding(get: {
            switch appState.selection ?? .home {
            case .home, .watchlist, .search, .settings: return appState.selection ?? .home
            default: return .libraries
            }
        }, set: { appState.selection = $0 })
    }

    var body: some View {
        Group {
            // Landscape phones can report regular width. Keep the same navigation
            // hierarchy and selection through rotation.
            if split {
                iPadSplitView
            } else {
                iPhoneTabView
                    .environment(\.horizontalSizeClass, .compact)
            }
        }
        .id(appState.homeRevision)
        .accessibilityHidden(appState.playbackScenes.owns(window.id) && appState.activeVideoSession != nil && !minimized)
        // Resizing one player keeps the decoder and progress reporter alive
        // while the viewer browses other tabs or rotates the device.
        .overlay(alignment: .bottomTrailing) {
            if appState.playbackScenes.owns(window.id), let item = appState.activeVideoItem, let session = appState.activeVideoSession, let reporter = appState.videoReporter {
                VideoPlayerOverlayView(item: item, session: session, detail: appState.activeVideoDetail, reporter: reporter, videoID: appState.videoID, minimized: $minimized,
                                       thumbnailSize: thumbnailSize, thumbnailInset: bottomBarHeight + 10)
                    .id(appState.videoID)
                    .environment(\.colorScheme, .dark)
            }
        }
        .onChange(of: appState.videoID) { _, _ in minimized = false }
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

    private var libraryIndex: some View {
        iOSLibrariesIndexView()
            .navigationDestination(for: SidebarDestination.self) { destination in
                switch destination {
                case .discover: DiscoverView()
                case .playlists: PlaylistsView()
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

    // Give each stack a real bottom boundary, including pushed Forms and Lists
    // that otherwise scroll underneath a TabView safe-area overlay.
    private var iPhoneTabView: some View {
        VStack(spacing: 0) {
            phonePages
                .simultaneousGesture(DragGesture(minimumDistance: 24).onEnded { value in
                    let delta = value.translation
                    guard abs(delta.height) > 32, abs(delta.height) > abs(delta.width) * 1.5 else { return }
                    tabsCondensed = delta.height < 0
                })
            phoneBar
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { bottomBarHeight = $0 }
        }
        .onChange(of: appState.selection) { tabsCondensed = false }
        .animation(reduceMotion ? nil : .smooth(duration: 0.24), value: compactTabs)
    }

    private var phonePages: some View {
        TabView(selection: selectedTab) {
            NavigationStack {
                HomeView().browseHeader("Home") {}
            }
            .contentMargins(.bottom, videoClearance, for: .scrollContent)
            .toolbar(.hidden, for: .tabBar)
            .tag(SidebarDestination.home)

            NavigationStack(path: libraryPath) {
                libraryIndex
            }
            .contentMargins(.bottom, videoClearance, for: .scrollContent)
            .toolbar(.hidden, for: .tabBar)
            .tag(SidebarDestination.libraries)

            NavigationStack {
                WatchlistView().browseHeader("Watchlist") {}
            }
            .contentMargins(.bottom, videoClearance, for: .scrollContent)
            .toolbar(.hidden, for: .tabBar)
            .tag(SidebarDestination.watchlist)

            NavigationStack {
                SearchView()
                    .browseHeader("Search") {}
            }
            .contentMargins(.bottom, videoClearance, for: .scrollContent)
            .toolbar(.hidden, for: .tabBar)
            .tag(SidebarDestination.search)

            NavigationStack {
                SettingsView().browseHeader("Settings") {}
            }
            .contentMargins(.bottom, videoClearance, for: .scrollContent)
            .toolbar(.hidden, for: .tabBar)
            .tag(SidebarDestination.settings)
        }
    }

    private var phoneBar: some View {
        VStack(spacing: 6) {
            MusicMiniPlayerView(music: appState.musicPlayer)
            HStack(spacing: 0) {
                tab(.home, "Home", "house")
                tab(.libraries, "Library", "rectangle.stack")
                tab(.watchlist, "Watchlist", "bookmark")
                tab(.search, "Search", "magnifyingglass")
                tab(.settings, "Settings", "gearshape")
            }
            .padding(4)
            .frame(maxWidth: compactTabs ? 272 : (heightClass == .compact ? 480 : 400))
            .modifier(PhoneTabGlass())
            .padding(.horizontal, 12)
            .padding(.bottom, 6)
        }
        .frame(maxWidth: .infinity)
    }

    @Environment(\.verticalSizeClass) private var heightClass

    private func tab(_ destination: SidebarDestination, _ name: String, _ symbol: String) -> some View {
        let active = selectedTab.wrappedValue == destination
        let landscape = heightClass == .compact
        let accent = CinlumTheme.accent(from: appState.settings.accentHex)
        return Button {
            tabsCondensed = false
            selectedTab.wrappedValue = destination
        } label: {
            let layout = landscape ? AnyLayout(HStackLayout(spacing: 7)) : AnyLayout(VStackLayout(spacing: 3))
            layout {
                Image(systemName: symbol).font(.system(size: 18, weight: .medium)).accessibilityHidden(true)
                if !compactTabs {
                    Text(name).cinlumText(.metadata).lineLimit(1).minimumScaleFactor(0.75)
                        .transition(.opacity)
                }
            }
            .frame(maxWidth: .infinity, minHeight: (landscape || compactTabs) ? 44 : 52)
            .background(active ? accent.opacity(0.14) : Color.clear, in: Capsule())
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(active ? accent : Color.primary.opacity(0.72))
        .accessibilityLabel(name)
        .accessibilityIdentifier("tab." + name)
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    private var sidebarTitle: some View {
        Text("Cinlum").font(.title2.bold()).fixedSize().accessibilityAddTraits(.isHeader)
    }

    private var iPadSplitView: some View {
        VStack(spacing: 0) {
            NavigationSplitView {
                VStack(spacing: 0) {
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
                    .contentMargins(.top, 0, for: .scrollContent)
                    .scrollContentBackground(.hidden)
                    Divider()
                    Button { appState.showProfileSwitcher = true } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "person.crop.circle.fill").font(.title2)
                            Text(appState.activeProfile?.name ?? "Default")
                                .font(.subheadline.weight(.medium)).lineLimit(1).truncationMode(.middle)
                            Spacer(minLength: 0)
                            Image(systemName: "chevron.up.chevron.down").font(.caption).foregroundStyle(.secondary)
                        }
                        .frame(minHeight: 48)
                        .padding(.horizontal, 18)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
                .navigationSplitViewColumnWidth(min: 238, ideal: 268, max: 312)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    if #available(iOS 26, *) {
                        ToolbarItem(placement: .topBarLeading) { sidebarTitle }
                            .sharedBackgroundVisibility(.hidden)
                    } else {
                        ToolbarItem(placement: .topBarLeading) { sidebarTitle }
                    }
                }
                .background(CinlumTheme.sidebar.ignoresSafeArea())
            } detail: {
                NavigationStack {
                    switch appState.selection ?? .home {
                    case .home: HomeView()
                    case .discover: DiscoverView()
                    case .explore: ExploreView()
                    case .watchlist: WatchlistView()
                    case .search: SearchView()
                    case .library(let key):
                        if let lib = appState.libraries.first(where: { "\($0.serverId)::\($0.id)" == key }) {
                            LibraryView(section: lib).id(lib.scopedID)
                        } else {
                            HomeView()
                        }
                    case .libraries: libraryIndex
                    case .playlists: PlaylistsView()
                    case .liveTV: LiveTVView()
                    case .downloads: DownloadsView()
                    case .watchTogether: WatchTogetherView()
                    case .settings: SettingsView()
                    }
                }
                .contentMargins(.bottom, videoClearance, for: .scrollContent)
            }
            MusicMiniPlayerView(music: appState.musicPlayer)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { bottomBarHeight = $0 }
        }
    }
}

private struct PhoneTabGlass: ViewModifier {
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    @ViewBuilder func body(content: Content) -> some View {
        if reduceTransparency {
            content.background(CinlumTheme.sidebar, in: Capsule())
                .overlay(Capsule().strokeBorder(.primary.opacity(0.15)))
        } else if #available(iOS 26, *) {
            content.glassEffect(.regular, in: Capsule())
        } else {
            content.background(.regularMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(.primary.opacity(0.1)))
                .shadow(color: .black.opacity(0.12), radius: 8, y: 3)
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

    @ViewBuilder
    private func destination<Label: View>(_ value: SidebarDestination, @ViewBuilder label: () -> Label) -> some View {
        NavigationLink(value: value, label: label)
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
        .browseHeader("Library") {
            Button { appState.showAddServerSheet = true } label: {
                Image(systemName: "plus").frame(width: 44, height: 44)
            }.accessibilityLabel("Add Server")
        }
    }
}

private extension View {
    func browseHeader<Actions: View>(_ title: String, @ViewBuilder actions: () -> Actions) -> some View {
        modifier(BrowseHeader(title: title, buttons: actions()))
    }
}

private struct BrowseHeader<Actions: View>: ViewModifier {
    @EnvironmentObject private var appState: AppState
    let title: String
    let buttons: Actions

    func body(content: Content) -> some View {
        content.toolbar(.hidden, for: .navigationBar)
            .safeAreaInset(edge: .top, spacing: 0) {
                HStack(spacing: 12) {
                    Text(title).cinlumText(.page)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("heading." + title)
                    Spacer()
                    buttons.buttonStyle(.plain).foregroundStyle(.tint).font(.title2)
                }
                .frame(minHeight: 48)
                .padding(.leading, CinlumLayout.inset)
                .padding(.trailing, 10)
                .background(CinlumTheme.background(for: appState.settings.themeMode))
            }
    }
}
