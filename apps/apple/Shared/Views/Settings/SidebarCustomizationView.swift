import SwiftUI

struct SidebarShortcut: Identifiable {
    let id: String
    let title: String
    let icon: String
    let destination: SidebarDestination

    static let main: [Self] = [
        .init(id: "home", title: "Home", icon: "house.fill", destination: .home),
        .init(id: "watchlist", title: "Watchlist", icon: "bookmark", destination: .watchlist),
        .init(id: "discover", title: "From Your Servers", icon: "sparkles.tv", destination: .discover),
        .init(id: "explore", title: "Catalogs & Requests", icon: "safari", destination: .explore),
        .init(id: "search", title: "Search", icon: "magnifyingglass", destination: .search)
    ]
    static let more: [Self] = [
        .init(id: "playlists", title: "Playlists", icon: "music.note.list", destination: .playlists),
        .init(id: "liveTV", title: "Live TV & DVR", icon: "tv.and.mediabox", destination: .liveTV),
        .init(id: "downloads", title: "Downloads", icon: "arrow.down.circle", destination: .downloads),
        .init(id: "watchTogether", title: "Watch Together", icon: "person.2.wave.2", destination: .watchTogether),
    ]
}

struct SidebarCustomizationView: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var sizeClass
    #endif

    private var shortcuts: [SidebarShortcut] {
        let all = SidebarShortcut.main + SidebarShortcut.more
        #if os(tvOS)
        return all.filter { ["discover", "explore", "watchlist", "playlists", "search", "liveTV", "watchTogether"].contains($0.id) }
        #elseif os(iOS)
        if sizeClass == .compact {
            return all.filter { shortcut in
                return ["discover", "explore", "playlists", "liveTV", "downloads", "watchTogether"].contains(shortcut.id)
            }
        }
        return all
        #else
        return all
        #endif
    }

    #if os(tvOS)
    @Namespace private var editorFocus
    #endif

    var body: some View {
        let libraries = orderedLibraries
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 5) {
                    #if os(iOS)
                    Text(sizeClass == .compact ? "Customize Navigation" : "Customize Sidebar").font(.title2.bold())
                    #else
                    Text("Customize Sidebar").font(.title2.bold())
                    #endif
                    Text("Choose your shortcuts and arrange your libraries.")
                        .font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Done") { dismiss() }
                    #if os(tvOS)
                    .prefersDefaultFocus(true, in: editorFocus)
                    #endif
            }
            .padding(24)
            Divider().opacity(0.3)
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("SHORTCUTS").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        ForEach(shortcuts) { shortcut in
                            HStack {
                                Label(shortcut.title, systemImage: shortcut.icon)
                                Spacer()
                                Toggle(shortcut.title, isOn: visibility(shortcut.id))
                                    .labelsHidden().sidebarToggleStyle()
                            }
                        }
                    }
                    .padding(18).frame(maxWidth: .infinity, alignment: .leading).background(surface, in: RoundedRectangle(cornerRadius: 14))
                    VStack(alignment: .leading, spacing: 12) {
                        Text("LIBRARIES").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        Text("Hidden libraries remain accessible through Search and Discover.")
                            .font(.caption).foregroundStyle(.secondary)
                        ForEach(libraries, id: \.scopedID) { library in
                            HStack(spacing: 10) {
                                #if os(iOS)
                                LibraryLabel(library: library, customization: true)
                                #else
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(appState.libraryTitle(library))
                                    Text(String(describing: library.serverType).capitalized).font(.caption).foregroundStyle(.secondary)
                                }
                                #endif
                                Spacer()
                                Toggle(appState.libraryTitle(library), isOn: visibility(library.scopedID))
                                    .labelsHidden().sidebarToggleStyle()
                                Button { move(library, by: -1) } label: { Image(systemName: "chevron.up") }
                                    .disabled(libraries.first?.scopedID == library.scopedID)
                                    .help("Move Up").accessibilityLabel("Move \(appState.libraryTitle(library)) Up")
                                Button { move(library, by: 1) } label: { Image(systemName: "chevron.down") }
                                    .disabled(libraries.last?.scopedID == library.scopedID)
                                    .help("Move Down").accessibilityLabel("Move \(appState.libraryTitle(library)) Down")
                            }
                            if library.scopedID != libraries.last?.scopedID { Divider().opacity(0.2) }
                        }
                        if libraries.isEmpty { Text("Your connected libraries will appear here.").foregroundStyle(.secondary) }
                    }
                    .padding(18).frame(maxWidth: .infinity, alignment: .leading).background(surface, in: RoundedRectangle(cornerRadius: 14))
                    Button("Restore Defaults") {
                        appState.settings.hiddenSidebarItems = []
                        appState.settings.sidebarLibraryOrder = []
                        appState.saveSettings()
                    }
                    .buttonStyle(.bordered)
                        #if os(tvOS)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                        #endif
                }.padding(24).blendedScrollbars()
            }
        }
        #if os(tvOS)
        .focusScope(editorFocus)
        .frame(maxWidth: 1400, maxHeight: .infinity)
        #elseif os(macOS)
        .frame(minWidth: 480, idealWidth: 540, maxWidth: 620, minHeight: 420, idealHeight: 640)
        #endif
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .cinlumControlTint(CinlumTheme.accent(from: appState.settings.accentHex))
    }

    private var surface: Color { CinlumTheme.surface(for: appState.settings.themeMode) }
    private var orderedLibraries: [LibrarySection] {
        let order = appState.settings.sidebarLibraryOrder
        return appState.libraries.sorted {
            let a = order.firstIndex(of: $0.scopedID) ?? Int.max
            let b = order.firstIndex(of: $1.scopedID) ?? Int.max
            return a == b ? $0.title.localizedStandardCompare($1.title) == .orderedAscending : a < b
        }
    }
    private func visibility(_ key: String) -> Binding<Bool> {
        Binding(get: { appState.sidebarVisible(key) }, set: { appState.setSidebarVisible(key, visible: $0) })
    }
    private func move(_ library: LibrarySection, by offset: Int) {
        let keys = orderedLibraries.map(\.scopedID)
        guard let index = keys.firstIndex(of: library.scopedID), keys.indices.contains(index + offset) else { return }
        appState.settings.sidebarLibraryOrder = appState.settings.sidebarLibraryOrder.swapping(
            library.scopedID, with: keys[index + offset], visible: keys)
        appState.saveSettings()
    }
}

private extension View {
    @ViewBuilder func sidebarToggleStyle() -> some View {
        #if os(tvOS)
        self
        #else
        self.toggleStyle(.switch).controlSize(.small)
        #endif
    }
}
