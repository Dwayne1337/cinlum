import SwiftUI

extension SidebarShortcut {
    static let compact = (main + more).filter { ["discover", "explore", "playlists", "liveTV", "downloads", "watchTogether"].contains($0.id) }

    // Library keys always contain "::". Keep shortcuts in a separate namespace
    // within the same profile order so a change survives a restart and export.
    var orderKey: String { "shortcut:" + id }
}

extension AppState {
    func orderedShortcuts(_ items: [SidebarShortcut]) -> [SidebarShortcut] {
        let order = settings.sidebarLibraryOrder
        return items.sorted {
            (order.firstIndex(of: $0.orderKey) ?? Int.max) < (order.firstIndex(of: $1.orderKey) ?? Int.max)
        }
    }
}

struct MobileLayoutSettings: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.horizontalSizeClass) private var sizeClass
    let home: Bool

    var body: some View {
        List {
            if home {
                homeRows
            } else {
                if sizeClass == .compact {
                    shortcuts("Media & Social", SidebarShortcut.compact)
                } else {
                    shortcuts("Shortcuts", SidebarShortcut.main)
                    shortcuts("More", SidebarShortcut.more)
                }
                libraryRows
            }
            Section {
                Button("Restore Defaults") {
                    if home {
                        appState.resetHomeLayout()
                    } else {
                        appState.settings.sidebarLibraryOrder = []
                        appState.settings.hiddenSidebarItems = []
                        appState.saveSettings()
                    }
                }
            }
        }
        .environment(\.editMode, .constant(.active))
        .scrollContentBackground(.hidden)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .navigationTitle(home ? "Home Screen" : "Sidebar")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func shortcuts(_ title: String, _ items: [SidebarShortcut]) -> some View {
        let rows = appState.orderedShortcuts(items)
        return Section(title) {
            ForEach(rows) { item in
                Toggle(isOn: sidebarVisibility(item.id)) {
                    Label(item.title, systemImage: item.icon)
                }
            }
            .onMove { move(rows.map(\.orderKey), from: $0, to: $1) }
        }
    }

    private var libraryRows: some View {
        let rows = appState.orderedLibraries
        return Section("Libraries") {
            if rows.isEmpty { Text("Connect a server to arrange your libraries.").foregroundStyle(.secondary) }
            ForEach(rows, id: \.scopedID) { library in
                Toggle(isOn: sidebarVisibility(library.scopedID)) {
                    LibraryLabel(library: library, customization: true)
                }
            }
            .onMove { move(rows.map(\.scopedID), from: $0, to: $1) }
        }
    }

    private var homeRows: some View {
        let rows = appState.orderedHomeHubs
        return Section("Sections") {
            if !appState.servers.isEmpty {
                Toggle("Featured Banner", isOn: Binding(get: { appState.homeFeaturedVisible },
                    set: { appState.setHomeSectionVisible("featured", visible: $0) }))
            }
            if rows.isEmpty { Text("Home sections appear when your server provides them.").foregroundStyle(.secondary) }
            ForEach(rows, id: \.id) { hub in
                Toggle(isOn: Binding(get: { appState.homeSectionVisible(hub.id) },
                                     set: { appState.setHomeSectionVisible(hub.id, visible: $0) })) {
                    if let library = appState.recentLibrary(hub) {
                        LibraryLabel(library: library, recent: true, customization: true)
                    } else {
                        Text(hub.title)
                    }
                }
            }
            .onMove { move(rows.map(\.id), from: $0, to: $1) }
        }
    }

    private func sidebarVisibility(_ id: String) -> Binding<Bool> {
        Binding(get: { appState.sidebarVisible(id) }, set: { appState.setSidebarVisible(id, visible: $0) })
    }

    private func move(_ keys: [String], from offsets: IndexSet, to destination: Int) {
        var reordered = keys
        reordered.move(fromOffsets: offsets, toOffset: destination)
        let path: WritableKeyPath<AppSettings, [String]> = home ? \.homeSectionOrder : \.sidebarLibraryOrder
        appState.settings[keyPath: path] = appState.settings[keyPath: path].replacingOrder(of: keys, with: reordered)
        appState.saveSettings()
    }
}
