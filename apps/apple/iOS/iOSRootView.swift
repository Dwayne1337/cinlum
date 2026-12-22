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
    @State private var musicBarHeight: CGFloat = 0
    @State private var tabViewBottom: CGFloat = 0
    @State private var tabAccessoryFrame: CGRect?
    @State private var spaceBesideTab: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.verticalSizeClass) private var heightClass
    private var split: Bool { UIDevice.current.userInterfaceIdiom == .pad && horizontalSizeClass == .regular }

    private var miniPlayer: MiniPlayerLayout {
        let compact = heightClass == .compact
        if split { return MiniPlayerLayout(compactHeight: compact, barHeight: musicBarHeight) }
        let barHeight = tabViewBottom - (tabAccessoryFrame?.minY ?? tabViewBottom)
        let canShare = minimized && !voiceOver && !reduceMotion && tabAccessoryFrame?.height == 0
        return MiniPlayerLayout(compactHeight: compact, barHeight: barHeight,
                                spaceBesideTab: canShare ? spaceBesideTab : 0)
    }

    private var videoClearance: CGFloat? {
        guard minimized, appState.activeVideoSession != nil,
              appState.playbackScenes.owns(window.id) else { return nil }
        return miniPlayer.scrollMargin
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
                                       thumbnail: miniPlayer)
                    .id(appState.videoID)
                    .animation(minimized && !reduceMotion ? .smooth(duration: miniPlayer.besideTab ? 0.24 : 0.15) : nil,
                               value: miniPlayer.besideTab)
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

    @ViewBuilder private var iPhoneTabView: some View {
        if #available(iOS 26, *) {
            phonePages
                .tabBarMinimizeBehavior(voiceOver || reduceMotion ? .never : .onScrollDown)
        } else {
            phonePages
        }
    }

    private var phonePages: some View {
        TabView(selection: selectedTab) {
            phoneTab(.home, "Home", "house") {
                NavigationStack {
                    HomeView().browseHeader("Home") {}
                }
            }
            phoneTab(.libraries, "Library", "rectangle.stack") {
                NavigationStack(path: libraryPath) {
                    libraryIndex
                }
            }
            phoneTab(.watchlist, "Watchlist", "bookmark") {
                NavigationStack {
                    WatchlistView().browseHeader("Watchlist") {}
                }
            }
            phoneTab(.search, "Search", "magnifyingglass") {
                NavigationStack {
                    SearchView().browseHeader("Search") {}
                }
            }
            phoneTab(.settings, "Settings", "gearshape") {
                NavigationStack {
                    SettingsView().browseHeader("Settings") {}
                }
            }
        }
        // The tab content and scene overlay live in separate hosting views.
        // Compare their bottom edges in the same window as the bar collapses.
        .onGeometryChange(for: CGFloat.self) { $0.frame(in: .global).maxY } action: {
            tabViewBottom = $0
        }
    }

    // Keep the video in the scene overlay so switching tabs preserves playback.
    // Lists and forms need a scroll margin to clear the floating player.
    private func phoneTab<Page: View>(
        _ destination: SidebarDestination, _ name: LocalizedStringKey, _ symbol: String,
        @ViewBuilder page: () -> Page
    ) -> some View {
        page()
            .contentMargins(.bottom, videoClearance, for: .scrollContent)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if selectedTab.wrappedValue == destination {
                    // The stack keeps a measurable edge even without a track.
                    VStack(spacing: 0) {
                        MusicMiniPlayerView(music: appState.musicPlayer)
                    }
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                        tabAccessoryFrame = $0
                    }
                    .background {
                        if #available(iOS 26, *), minimized, !voiceOver, !reduceMotion {
                            TabBarSpaceReader(space: $spaceBesideTab)
                                .allowsHitTesting(false)
                                .onDisappear { spaceBesideTab = 0 }
                        }
                    }
                }
            }
            .tabItem { Label(name, systemImage: symbol) }
            .tag(destination)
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
                                    let destination = SidebarDestination.library(lib.scopedID)
                                    LibraryLabel(library: lib, selected: appState.selection == destination)
                                        .tag(destination)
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
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { musicBarHeight = $0 }
        }
    }
}

// A minimized tab bar keeps its full frame and safe area. Measure the room
// beside the visible controls so taps and scrolling both move the player.
@available(iOS 26, *)
private struct TabBarSpaceReader: UIViewRepresentable {
    @Binding var space: CGFloat

    func makeUIView(context: Context) -> Reader {
        let reader = Reader()
        reader.report = { space = $0 }
        return reader
    }

    func updateUIView(_ reader: Reader, context: Context) {}

    final class Reader: UIView {
        var report: ((CGFloat) -> Void)?
        private weak var bar: UITabBar?
        private var previous: CGFloat?
        // A passive link only observes updates UIKit is already producing.
        private lazy var updates = UIUpdateLink(view: self) { [weak self] _, _ in self?.measure() }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            bar = nil
            previous = nil
            updates.isEnabled = window != nil
        }

        private func measure() {
            if bar == nil {
                var responder = next
                while let current = responder, bar == nil {
                    bar = (current as? UIViewController)?.tabBarController?.tabBar
                    responder = current.next
                }
            }
            guard let bar else { return }
            let controls = bar.subviews.reduce(CGRect.null) { area, view in
                view.isHidden || view.frame.isEmpty ? area : area.union(view.frame)
            }
            let free = MiniPlayerLayout.trailingSpace(
                beside: bar.isHidden ? .null : controls, in: bar.safeAreaLayoutGuide.layoutFrame,
                rightToLeft: bar.effectiveUserInterfaceLayoutDirection == .rightToLeft
            )
            if previous != free {
                previous = free
                report?(free)
            }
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

// The phone's fixed header covers the native spinner once the pull settles.
struct HomeRefreshPreference: PreferenceKey {
    static let defaultValue = false
    static func reduce(value: inout Bool, nextValue: () -> Bool) {
        value = value || nextValue()
    }
}

private struct BrowseHeader<Actions: View>: ViewModifier {
    @EnvironmentObject private var appState: AppState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var refreshing = false
    let title: String
    let buttons: Actions

    func body(content: Content) -> some View {
        content.toolbar(.hidden, for: .navigationBar)
            .onPreferenceChange(HomeRefreshPreference.self) { refreshing = $0 }
            .safeAreaInset(edge: .top, spacing: 0) {
                HStack(spacing: 12) {
                    Text(title).cinlumText(.page)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("heading." + title)
                    if refreshing {
                        ProgressView()
                            .controlSize(.small)
                            .tint(CinlumTheme.accent(from: appState.settings.accentHex))
                            .accessibilityLabel("Refreshing Home")
                            .transition(.opacity)
                    }
                    Spacer()
                    buttons.buttonStyle(.plain).foregroundStyle(.tint).font(.title2)
                }
                .frame(minHeight: 48)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: refreshing)
                .padding(.leading, CinlumLayout.inset)
                .padding(.trailing, 10)
                .background(CinlumTheme.background(for: appState.settings.themeMode))
            }
    }
}
