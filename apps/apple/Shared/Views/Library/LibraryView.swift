import SwiftUI

struct LibraryView: View {
    let section: LibrarySection

    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    @State private var items: [MediaItem] = []
    @State private var isLoading = false
    @State private var loadError: String?
    @State private var nextOffset: Int32?
    private var fixedShowRoot: Bool { section.kind == .shows && section.serverType != .plex }
    private var supportsFilters: Bool { !collectionsMode && !(folderMode && section.serverType == .plex) }
    @State private var loadToken = UUID()
    @State private var pageTask: Task<Void, Never>?
    @State private var totalCount: Int32?
    @State private var loadedSection: String?
    @State private var loadedIDs = Set<String>()
    @State private var sortBy = "title"
    @State private var sortDescending = false
    @State private var unwatchedOnly = false
    @State private var favoritesOnly = false
    @State private var folderMode = false
    @State private var collectionsMode = false
    @State private var selectedLetter: String?
    @State private var folderStack: [(id: String, title: String)] = []
    @State private var selectedItem: MediaItem?
    @State private var shuffle = LibraryShuffle()

    private let alphabet = ["#"] + (65...90).map { String(UnicodeScalar($0)) }

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var surfaceColor: Color {
        CinlumTheme.surface(for: appState.settings.themeMode)
    }

    var body: some View {
        VStack(spacing: 0) {
            #if os(iOS)
            phoneFilterBar
            #else
            headerAndFilterBar
            #endif
            Divider().opacity(0.25)
            if let error = loadError {
                HStack(spacing: 10) {
                    Image(systemName: "wifi.exclamationmark").foregroundStyle(.orange)
                    Text(error).font(.subheadline).foregroundStyle(.secondary)
                    Spacer()
                    Button("Retry") { requestPage(offset: nextOffset ?? 0) }.disabled(isLoading)
                }.padding(16)
            }

            HStack(spacing: 0) {
                Group {
                    if isLoading && items.isEmpty {
                        ProgressView("Loading \(section.title)...")
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else if items.isEmpty {
                        ContentUnavailableView(
                            loadError == nil ? "No Items Found" : "Library Unavailable",
                            systemImage: loadError == nil ? "film.stack" : "wifi.exclamationmark",
                            description: Text(loadError == nil ? "Try adjusting your filters or refresh the library." : "Your library could not be loaded. Use Retry to reconnect.")
                        )
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else {
                        #if os(iOS)
                        GeometryReader { proxy in
                            let available = max(1, proxy.size.width - 2 * CinlumLayout.inset)
                            let columns = max(2, Int((available + 14) / 148))
                            let width = max(1, (available - 14 * CGFloat(columns - 1)) / CGFloat(columns))
                            libraryGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 14), count: columns), width: width)
                        }
                        #else
                        let cardWidth: CGFloat = CinlumLayout.tv(section.kind == .music ? 168 : 162, 268)
                        libraryGrid(columns: [GridItem(.adaptive(minimum: cardWidth, maximum: cardWidth + 12), spacing: 20)])
                        #endif
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)

                #if os(macOS)
                // Dedicated right column for the A-Z jump pill so it never overlaps the scrollbar
                if !folderMode && !collectionsMode {
                    VStack {
                        Spacer(minLength: 8)
                        VStack(spacing: 2) {
                            Button {
                                selectedLetter = nil
                                reload()
                            } label: {
                                ZStack {
                                    Circle()
                                        .fill(selectedLetter == nil ? accentColor : .clear)
                                        .frame(width: 18, height: 18)
                                    Text("•")
                                        .font(.system(size: 12, weight: .bold))
                                        .foregroundStyle(selectedLetter == nil ? .black : .secondary)
                                }
                                .frame(width: 18, height: 18)
                            }
                            .buttonStyle(.plain)
                            .help("Show All")

                            ForEach(alphabet, id: \.self) { letter in
                                let isSelected = selectedLetter == letter
                                Button {
                                    selectedLetter = isSelected ? nil : letter
                                    reload()
                                } label: {
                                    ZStack {
                                        Circle()
                                            .fill(isSelected ? accentColor : .clear)
                                            .frame(width: 18, height: 18)
                                        Text(letter)
                                            .font(.system(size: 9.5, weight: isSelected ? .bold : .medium, design: .rounded))
                                            .foregroundStyle(isSelected ? .black : .secondary)
                                    }
                                    .frame(width: 18, height: 18)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                        .padding(.vertical, 8)
                        .padding(.horizontal, 5)
                        .background(surfaceColor, in: Capsule())
                        .overlay(Capsule().strokeBorder(.white.opacity(0.08), lineWidth: 1))
                        Spacer(minLength: 8)
                    }
                    .padding(.leading, 4)
                    .padding(.trailing, 12)
                }
                #endif
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .navigationDestination(item: $selectedItem) { item in
            MediaDetailView(serverId: item.serverId, itemId: item.id, previewItem: item)
        }
        .onAppear { shuffle.show(section.scopedID) }
        .onChange(of: section.scopedID) { _, id in shuffle.show(id) }
        .onDisappear {
            shuffle.show(nil)
            pageTask?.cancel()
            loadToken = UUID()
            isLoading = false
        }
        .task(id: section.scopedID) {
            if loadedSection != section.scopedID {
                loadedSection = section.scopedID
                folderMode = section.kind == .homeVideos
                folderStack = []
                collectionsMode = false
                selectedLetter = nil
                reload()
            } else if items.isEmpty && !isLoading {
                requestPage()
            }
        }
    }

    // Pagination changes the read token, but the cards still belong to the same query.
    private var browseQuery: LibraryQuery? {
        guard !collectionsMode else { return nil }
        return LibraryQuery(
            serverId: section.serverId,
            libraryId: section.id,
            sortBy: sortBy,
            sortDescending: sortDescending,
            unwatchedOnly: unwatchedOnly,
            favoritesOnly: favoritesOnly,
            genre: nil,
            year: nil,
            letter: selectedLetter,
            // The recursive Jellyfin/Emby endpoint also returns every season and episode.
            // Browse the root of TV libraries first; drill down through the show detail.
            folderMode: folderMode || fixedShowRoot,
            folderId: folderStack.last?.id,
            offset: 0,
            limit: 120
        )
    }

    private func libraryGrid(columns: [GridItem], width: CGFloat? = nil) -> some View {
        let query = browseQuery
        return ScrollView {
            LazyVGrid(columns: columns, alignment: .leading, spacing: 24) {
                ForEach(items, id: \.id) { item in
                    MediaCardView(
                        item: item,
                        style: section.kind == .music ? .square : .poster,
                        gridWidth: width,
                        onTap: {
                            if item.mediaType == .folder {
                                guard items.contains(where: { $0.id == item.id }) else { return }
                                folderStack.append((item.id, item.title))
                                reload()
                            } else {
                                selectedItem = item
                            }
                        },
                        onPlay: {
                            Task { await appState.playMedia(item, scene: scene) }
                        },
                        onWatchedChanged: { updated in
                            guard shuffle.accepts(section.scopedID), query == browseQuery,
                                  items.contains(where: { $0.scopedID == updated.scopedID }) else { return }
                            items.updateWatched(updated)
                            if query?.unwatchedOnly == true && updated.isWatched { reload() }
                        }
                    )
                    .onAppear {
                        guard let offset = nextOffset, loadError == nil, !isLoading,
                              items.suffix(12).contains(where: { $0.scopedID == item.scopedID }) else { return }
                        requestPage(offset: offset)
                    }
                }
            }
            .padding(.horizontal, CinlumLayout.inset)
            .padding(.vertical, 20)
            .blendedScrollbars()
            if isLoading { ProgressView("Loading more…").padding() }
        }
    }

    #if os(iOS)
    private var phoneFilterBar: some View {
        HStack(spacing: 12) {
            if !folderStack.isEmpty {
                Button("Parent folder", systemImage: "arrow.up.left") {
                    folderStack.removeLast()
                    reload()
                }.labelStyle(.iconOnly)
            }
            VStack(alignment: .leading, spacing: 3) {
                Label(appState.librarySource(section), systemImage: section.kind.libraryIcon)
                    .font(.subheadline.weight(.medium)).lineLimit(1).truncationMode(.middle)
                HStack(spacing: 5) {
                    if unwatchedOnly { Text("Unwatched ·") }
                    if let totalCount { Text("\(totalCount) titles") }
                    else { Text("\(items.count) \(items.count == 1 ? "item" : "items")") }
                }.font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Menu {
                Picker("Sort by", selection: $sortBy) {
                    Text("Title").tag("title")
                    Text("Year").tag("year")
                    Text("Rating").tag("rating")
                    Text("Recently Added").tag("added")
                    Text("Duration").tag("duration")
                }
                .disabled(!supportsFilters)
                Button(sortDescending ? "Sort Ascending" : "Sort Descending", systemImage: sortDescending ? "arrow.up" : "arrow.down") {
                    sortDescending.toggle()
                    reload()
                }
                .disabled(!supportsFilters)
                Divider()
                if !folderMode && !collectionsMode {
                    Menu("Starts with") {
                        Picker("Initial", selection: $selectedLetter) {
                            Text("All titles").tag(String?.none)
                            ForEach(alphabet, id: \.self) { Text($0).tag(Optional($0)) }
                        }
                    }
                }
                filterControls
            } label: {
                let active = unwatchedOnly || favoritesOnly || folderMode || collectionsMode || selectedLetter != nil
                Image(systemName: active ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                    .font(.title2).frame(width: 44, height: 44)
            }
            .accessibilityLabel("Sort and filter")
            .onChange(of: sortBy) { _, _ in reload() }
            .onChange(of: selectedLetter) { _, _ in reload() }
            shuffleButton.labelStyle(.iconOnly).frame(width: 44, height: 44)
        }
        .padding(.horizontal, CinlumLayout.inset).padding(.vertical, 8)
        .navigationTitle(folderStack.last?.title ?? section.title)
        .navigationBarTitleDisplayMode(.inline)
    }
    #endif

    private var headerAndFilterBar: some View {
        HStack(spacing: 12) {
            if !folderStack.isEmpty {
                Button {
                    folderStack.removeLast()
                    reload()
                } label: {
                    Image(systemName: "chevron.left")
                        .font(.system(size: CinlumLayout.tv(13, 26), weight: .bold))
                        .frame(width: CinlumLayout.tv(28, 56), height: CinlumLayout.tv(28, 56))
                        .background(surfaceColor, in: Circle())
                }
                .buttonStyle(.plain)
            }

            VStack(alignment: .leading, spacing: 1) {
                Text(folderStack.last?.title ?? section.title)
                    .cinlumText(.page)
                Text("\(loadError == nil ? "\(items.count) \(items.count == 1 ? "item" : "items")" : "Unavailable") • \(appState.sourceName(section.serverId, fallback: section.serverName))")
                    .cinlumText(.metadata)
                    .foregroundStyle(.secondary)
            }

            Spacer(minLength: 16)

            // Sort menu pill
            HStack(spacing: 6) {
                Picker("", selection: $sortBy) {
                    Text("Title").tag("title")
                    Text("Year").tag("year")
                    Text("Rating").tag("rating")
                    Text("Recently Added").tag("added")
                    Text("Duration").tag("duration")
                }
                .labelsHidden()
                .frame(width: CinlumLayout.tv(130, 380))
                .onChange(of: sortBy) { _, _ in reload() }

                Button {
                    sortDescending.toggle()
                    reload()
                } label: {
                    Image(systemName: sortDescending ? "arrow.down" : "arrow.up")
                        .font(.system(size: CinlumLayout.tv(11, 23), weight: .semibold))
                        #if !os(tvOS)
                        .foregroundStyle(.secondary)
                        .frame(width: CinlumLayout.tv(26, 54), height: CinlumLayout.tv(26, 54))
                        .background(surfaceColor, in: RoundedRectangle(cornerRadius: 7))
                        #endif
                }
                #if !os(tvOS)
                .buttonStyle(.plain)
                #endif
                .help("Toggle Sort Direction")
            }
            .disabled(!supportsFilters)

            #if os(tvOS)
            Menu("Filters") {
                if !folderMode && !collectionsMode {
                    Picker("Starts with", selection: $selectedLetter) {
                        Text("All titles").tag(String?.none)
                        ForEach(alphabet, id: \.self) { Text($0).tag(Optional($0)) }
                    }
                }
                filterControls
            }
            .onChange(of: selectedLetter) { _, _ in reload() }
            #else
            filterControls
            #endif

            shuffleButton
        }
        .padding(.horizontal, CinlumLayout.inset)
        .padding(.vertical, CinlumLayout.tv(14, 30))
    }

    @ViewBuilder private var filterControls: some View {
        filterPill("Unwatched", active: unwatchedOnly) {
            unwatchedOnly.toggle()
            reload()
        }.disabled(!supportsFilters)

        if section.serverType != .plex {
            filterPill("Favorites", active: favoritesOnly) {
                favoritesOnly.toggle()
                reload()
            }.disabled(!supportsFilters)
        }

        if fixedShowRoot {
            if !collectionsMode { Label("Shows only", systemImage: "tv").foregroundStyle(.secondary) }
        } else {
            filterPill("Folders", active: folderMode) {
                selectedLetter = nil
                folderMode.toggle()
                collectionsMode = false
                folderStack = []
                reload()
            }
        }

        filterPill("Collections", active: collectionsMode) {
            folderStack = []
            selectedLetter = nil
            collectionsMode.toggle()
            folderMode = false
            reload()
        }
    }

    private var shuffleButton: some View {
        Button {
            let library = section.scopedID
            guard shuffle.accepts(library), let intent = appState.reservePlayback(in: scene) else { return }
            let folder = folderStack.last?.id
            shuffle.task?.cancel()
            shuffle.task = Task {
                @MainActor func current() -> Bool {
                    shuffle.accepts(library) && appState.isCurrent(intent) && folder == folderStack.last?.id
                }
                guard current() else { return }
                do {
                    let shuffled = try await section.shuffledItem(in: folder, engine: appState.engine)
                    guard current() else { return }
                    guard let first = shuffled else {
                        if folder != nil { appState.errorBanner = "No playable items in this folder." }
                        return
                    }
                    shuffle.task = nil
                    await appState.playMedia(first, scene: scene)
                } catch {
                    if current() { appState.errorBanner = error.userFacingMessage }
                }
            }
        } label: {
            Label("Shuffle", systemImage: "shuffle")
                .font(.system(size: CinlumLayout.tv(12.5, 25), weight: .semibold))
                #if os(iOS)
                .font(.title3).frame(width: 44, height: 44)
                #elseif os(macOS)
                .foregroundStyle(.black)
                .padding(.horizontal, 14)
                .padding(.vertical, 7)
                .background(accentColor, in: Capsule())
                #endif
        }
        #if os(macOS)
        .buttonStyle(.plain)
        #endif
    }

    private func filterPill(_ title: String, active: Bool, action: @escaping () -> Void) -> some View {
        #if os(tvOS) || os(iOS)
        Button(action: action) {
            if active { Label(title, systemImage: "checkmark") } else { Text(title) }
        }
        #else
        Button(action: action) {
            Text(title)
                .font(.system(size: CinlumLayout.tv(12.5, 25), weight: active ? .semibold : .medium))
                .foregroundStyle(active ? .black : .secondary)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(active ? accentColor : surfaceColor, in: Capsule())
                .overlay(
                    Capsule().strokeBorder(active ? .clear : .white.opacity(0.08), lineWidth: 1)
                )
        }
        .buttonStyle(.plain)
        #endif
    }

    private func reload() {
        if !supportsFilters {
            unwatchedOnly = false
            favoritesOnly = false
            sortBy = "title"
            sortDescending = false
        }
        requestPage()
    }

    private func requestPage(offset: Int32 = 0) {
        guard offset == 0 || (!isLoading && offset == nextOffset) else { return }
        pageTask?.cancel()
        let token = UUID()
        loadToken = token
        if offset == 0 {
            items = []
            loadedIDs = []
            nextOffset = nil
            totalCount = nil
        }
        isLoading = true
        loadError = nil
        pageTask = Task {
            guard !Task.isCancelled, loadToken == token else { return }
            await loadItems(offset: offset, token: token)
        }
    }

    private func loadItems(offset: Int32, token: UUID) async {
        // A server or a stale connection can outlive the UI request. Release
        // the spinner and retire the reply even when cancellation is delayed.
        let timeout = Task {
            try await Task.sleep(for: .seconds(20))
            guard token == loadToken else { return }
            loadToken = UUID()
            pageTask?.cancel()
            isLoading = false
            loadError = "The library took too long to respond. Try again."
        }
        defer {
            timeout.cancel()
            if token == loadToken { isLoading = false }
        }
        guard var query = browseQuery else {
            do {
                let result = try await appState.engine.getCollections(serverId: section.serverId, libraryId: section.id)
                if token == loadToken { items = result }
            } catch { if token == loadToken { loadError = error.userFacingMessage } }
            return
        }
        query.offset = offset
        do {
            let page = try await appState.engine.getLibraryPage(query: query)
            guard token == loadToken, !Task.isCancelled else { return }
            let fresh = page.items.filter { loadedIDs.insert($0.scopedID).inserted }
            totalCount = page.totalCount ?? totalCount
            nextOffset = fresh.isEmpty ? nil : page.nextOffset(after: offset)
            items.append(contentsOf: fresh)
        } catch { if token == loadToken { loadError = error.userFacingMessage } }
    }
}
