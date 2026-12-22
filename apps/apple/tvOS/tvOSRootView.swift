import SwiftUI

struct tvOSRootView: View {
    @EnvironmentObject private var appState: AppState
    private var selectedTab: Binding<SidebarDestination> {
        Binding(get: {
            (appState.selection ?? .home).tvTab(hidden: appState.settings.hiddenSidebarItems)
        }, set: { appState.selection = $0 })
    }

    var body: some View {
        TabView(selection: selectedTab) {
            NavigationStack {
                HomeView()
            }
            .tabItem { Label("Home", systemImage: "house.fill") }
            .tag(SidebarDestination.home)
            if appState.sidebarVisible("discover") {
                NavigationStack {
                    DiscoverView()
                }
                .tabItem { Label("Servers", systemImage: "sparkles.tv") }
                .tag(SidebarDestination.discover)
            }
            NavigationStack {
                tvOSLibrariesView()
            }
            .tabItem { Label("Libraries", systemImage: "rectangle.stack.fill") }
            .tag(SidebarDestination.libraries)
            if appState.sidebarVisible("watchlist") {
                NavigationStack { WatchlistView() }
                    .tabItem { Label("Watchlist", systemImage: "bookmark") }
                    .tag(SidebarDestination.watchlist)
            }
            if appState.sidebarVisible("explore") {
                NavigationStack {
                    ExploreView()
                }
                .tabItem { Label("Catalogs", systemImage: "safari") }
                .tag(SidebarDestination.explore)
            }
            if appState.sidebarVisible("search") {
                NavigationStack {
                    SearchView()
                }
                .tabItem { Label("Search", systemImage: "magnifyingglass") }
                .tag(SidebarDestination.search)
            }
            if appState.sidebarVisible("liveTV") {
                NavigationStack {
                    LiveTVView()
                }
                .tabItem { Label("Live TV", systemImage: "tv.and.mediabox") }
                .tag(SidebarDestination.liveTV)
            }
            if appState.sidebarVisible("watchTogether") {
                NavigationStack {
                    WatchTogetherView()
                }
                .tabItem { Label("Watch Together", systemImage: "person.2.wave.2") }
                .tag(SidebarDestination.watchTogether)
            }
            NavigationStack {
                tvOSSettingsContainerView()
            }
            .tabItem { Label("Settings", systemImage: "gearshape") }
            .tag(SidebarDestination.settings)
        }
        .safeAreaInset(edge: .bottom) { MusicMiniPlayerView(music: appState.musicPlayer) }
        .id(appState.homeRevision)
        .sheet(item: $appState.copyPickerItem) { item in CopyPickerSheet(item: item) }
        .fullScreenCover(isPresented: Binding(
            get: { appState.activeVideoSession != nil && appState.activeVideoItem != nil },
            set: { if !$0 && appState.activeVideoSession != nil { appState.closeVideoPlayer() } }
        )) {
            if let item = appState.activeVideoItem, let session = appState.activeVideoSession, let reporter = appState.videoReporter {
                VideoPlayerOverlayView(item: item, session: session, detail: appState.activeVideoDetail, reporter: reporter, videoID: appState.videoID)
                    .preferredColorScheme(.dark)
                    .id(appState.videoID)
            }
        }
        .pickerStyle(.menu)
        .preferredColorScheme(CinlumTheme.colorScheme(for: appState.settings.themeMode))
        .fullScreenCover(isPresented: $appState.showAddServerSheet) {
            AddServerSheet()
        }
        .fullScreenCover(isPresented: $appState.showProfileSwitcher) {
            ProfileSwitcherSheet()
        }
        .alert("Error", isPresented: Binding(
            get: { appState.errorBanner != nil },
            set: { if !$0 { appState.errorBanner = nil } }
        )) {
            Button("OK", role: .cancel) { appState.errorBanner = nil }
        } message: {
            Text(appState.errorBanner ?? "")
        }
    }
}

private struct tvOSLibrariesView: View {
    @EnvironmentObject private var appState: AppState

    var body: some View {
        ScrollView {
            if appState.sidebarVisible("playlists") {
                NavigationLink {
                    PlaylistsView()
                } label: {
                    Label("Playlists", systemImage: "music.note.list")
                }
                .padding(.vertical, 24)
            }
            if appState.libraries.isEmpty {
                VStack(spacing: 24) {
                    Image(systemName: "server.rack")
                        .font(.system(size: 64))
                        .foregroundStyle(.secondary)
                    Text("No Libraries Connected")
                        .font(.title2.bold())
                    Button("Connect Media Server") {
                        appState.showAddServerSheet = true
                    }
                    .buttonStyle(.borderedProminent)
                }
                .frame(maxWidth: .infinity, minHeight: 500)
            } else if appState.visibleLibraries.isEmpty {
                ContentUnavailableView("All Libraries Hidden", systemImage: "eye.slash",
                    description: Text("Show libraries in Settings → Sidebar."))
            } else {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 490), spacing: 36)], spacing: 36) {
                    ForEach(appState.visibleLibraries, id: \.scopedID) { lib in
                        NavigationLink {
                            LibraryView(section: lib).id(lib.scopedID)
                        } label: {
                            HStack(spacing: 20) {
                                Image(systemName: lib.kind == .music ? "music.note" : (lib.kind == .shows ? "tv" : "film"))
                                    .font(.system(size: 36))
                                    .foregroundStyle(CinlumTheme.accent(from: appState.settings.accentHex))
                                    .frame(width: 60)
                                VStack(alignment: .leading, spacing: 6) {
                                    Text(lib.title).font(.headline).foregroundStyle(.primary)
                                    Text(appState.sourceName(lib.serverId, fallback: lib.serverName)).font(.subheadline).foregroundStyle(.secondary)
                                }
                                Spacer()
                            }
                            .padding(24)
                            .frame(maxWidth: .infinity)
                            .background(CinlumTheme.surface(for: appState.settings.themeMode), in: RoundedRectangle(cornerRadius: 18))
                        }
                        .buttonStyle(.card)
                    }
                }
                .padding(48)
            }
        }
        .cinlumPageTitle("Libraries")
    }
}

private struct tvOSSettingsContainerView: View {
    @EnvironmentObject private var appState: AppState

    var body: some View {
        VStack(spacing: 24) {
            HStack(spacing: 20) {
                Button {
                    appState.showProfileSwitcher = true
                } label: {
                    Label("Profile: \(appState.activeProfile?.name ?? "Default")", systemImage: "person.crop.circle")
                }
                .buttonStyle(.bordered)

                Button {
                    appState.showAddServerSheet = true
                } label: {
                    Label("Connect Server", systemImage: "plus.circle")
                }
                .buttonStyle(.borderedProminent)
            }
            SettingsView()
        }
    }
}
