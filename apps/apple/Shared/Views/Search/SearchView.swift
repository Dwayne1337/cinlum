import SwiftUI

struct SearchView: View {
    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    @State private var query = ""
    @State private var results: SearchResults?
    @State private var isSearching = false
    @State private var noServers = false
    @State private var searchTask: Task<Void, Never>?
    @State private var searchError: String?
    @State private var submittedQuery = ""
    @State private var selectedItem: MediaItem?

    init(initialQuery: String = "") {
        _query = State(initialValue: initialQuery)
    }

    private var suggestions: some View {
        let hubs = appState.discoveryHubs.filter { !$0.items.isEmpty }
        let fallback = hubs.isEmpty ? uniqueSearchSuggestions(from: appState.visibleHomeHubs.lazy.flatMap(\.items)) : []
        let catalogs = appState.exploreResult?.suggestionRows ?? []
        let failed = appState.exploreResult?.suggestionsFailed ?? appState.exploreFailed
        let loading = appState.isLoadingExplore || appState.isLoadingDiscover
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: 22) {
                HStack {
                    Text("Suggested for you").cinlumText(.section)
                    Spacer()
                    Button {
                        Task { await refreshSuggestions() }
                    } label: {
                        Image(systemName: "arrow.clockwise").frame(minWidth: 44, minHeight: 44)
                    }
                    .accessibilityLabel("Refresh suggestions")
                    .disabled(loading)
                }
                .padding(.horizontal, CinlumLayout.inset)
                ForEach(hubs, id: \.id) { hub in
                    sectionRow(hub.title, items: hub.items, style: .poster)
                }
                if !fallback.isEmpty {
                    sectionRow("From your libraries", items: fallback, style: .poster)
                }
                ForEach(catalogs, id: \.id) { row in
                    CatalogMatches(title: row.title, items: row.items)
                }
                if loading {
                    ProgressView("Loading suggestions…").frame(maxWidth: .infinity)
                }
                if failed || !appState.serverErrors.isEmpty {
                    Text("Some suggestions could not be loaded. Try Refresh.")
                        .foregroundStyle(.secondary).padding(.horizontal, CinlumLayout.inset)
                } else if !loading && hubs.isEmpty && fallback.isEmpty && catalogs.isEmpty {
                    if appState.servers.isEmpty {
                        Button("Connect a media server") { appState.showAddServerSheet = true }
                            .padding(.horizontal, CinlumLayout.inset)
                    } else {
                        Text("No suggestions available.").foregroundStyle(.secondary)
                            .padding(.horizontal, CinlumLayout.inset)
                    }
                }
            }
            .padding(.bottom, 40)
        }
        .task(id: appState.seerrNeedsSave ? nil : appState.seerrRevision) {
            guard appState.exploreResult == nil, !appState.seerrNeedsSave else { return }
            await appState.refreshExplore()
        }
        .refreshable { await refreshSuggestions() }
    }

    private func refreshSuggestions() async {
        async let home: Void = appState.refreshAll()
        if !appState.seerrNeedsSave { await appState.refreshExplore() }
        await home
    }

    var body: some View {
        VStack(spacing: 0) {
            CinlumSearchBar(
                placeholder: "Search all libraries",
                text: $query,
                onSubmit: { performSearch(query) },
                onClear: clearSearch
            )
            .padding(.horizontal, CinlumLayout.inset)
            .padding(.top, 20)
            .padding(.bottom, 12)

            if let failed = results?.failedServers, !failed.isEmpty {
                Text("Search incomplete. Could not reach " + failed.joined(separator: ", ")).foregroundStyle(.secondary)
                Button("Retry") { performSearch(submittedQuery) }
            }
            if isSearching {
                ProgressView("Searching all connected servers...")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if noServers {
                ContentUnavailableView {
                    Label("No Servers Connected", systemImage: "server.rack")
                } actions: {
                    Button("Add Server") { appState.showAddServerSheet = true }
                }
            } else if let searchError {
                ContentUnavailableView("Search Unavailable", systemImage: "wifi.exclamationmark", description: Text(searchError))
                Button("Retry") { performSearch(submittedQuery) }
            } else if let res = results, res.movies.isEmpty && res.shows.isEmpty && res.episodes.isEmpty && res.music.isEmpty && res.people.isEmpty {
                if res.failedServers.isEmpty {
                    ContentUnavailableView.search(text: submittedQuery)
                } else {
                    ContentUnavailableView("No Matches on Responding Servers", systemImage: "wifi.exclamationmark")
                }
            } else if let res = results {
                ScrollView {
                    VStack(alignment: .leading, spacing: 26) {
                        if !res.movies.isEmpty { sectionRow("Movies", items: res.movies, style: .poster) }
                        if !res.shows.isEmpty { sectionRow("TV Shows", items: res.shows, style: .poster) }
                        if !res.episodes.isEmpty { sectionRow("Episodes", items: res.episodes, style: .landscape) }
                        if !res.music.isEmpty { sectionRow("Music", items: res.music, style: .square) }
                        if !res.people.isEmpty {
                            PeopleRow(title: "People", credits: res.uniquePeople, server: nil)
                        }
                    }
                    .padding(.bottom, 40)
                }
            } else {
                suggestions
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .onDisappear { cancelPendingSearch() }
        .onAppear {
            if results == nil && !query.isEmpty { performSearch(query) }
        }
        .onChange(of: query) { _, value in
            clearSearch()
            let term = value.trimmingCharacters(in: .whitespacesAndNewlines)
            guard term.count >= 2 else { return }
            searchTask = Task {
                do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
                guard !Task.isCancelled else { return }
                performSearch(term)
            }
        }
        .navigationDestination(item: $selectedItem) { item in
            MediaDetailView(serverId: item.serverId, itemId: item.id, previewItem: item)
        }
    }

    private func sectionRow(_ title: String, items: [MediaItem], style: MediaCardView.CardStyle) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).cinlumText(.section).padding(.horizontal, CinlumLayout.inset)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: CinlumLayout.tv(16, 36)) {
                    ForEach(items, id: \.scopedID) { item in
                        MediaCardView(
                            item: item,
                            style: style,
                            onTap: { selectedItem = item },
                            onPlay: { Task { await appState.playMedia(item, scene: scene) } },
                            onWatchedChanged: { results?.updateWatched($0) }
                        )
                    }
                }
                .padding(.horizontal, CinlumLayout.inset)
            }
        }
    }

    private func cancelPendingSearch() {
        searchTask?.cancel()
        searchTask = nil
        isSearching = false
    }

    private func clearSearch() {
        cancelPendingSearch()
        noServers = false
        results = nil
        searchError = nil
    }

    private func performSearch(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        clearSearch()
        submittedQuery = trimmed
        guard !appState.servers.isEmpty else { noServers = true; return }
        isSearching = true
        searchTask = Task {
            do {
                let response = try await appState.engine.searchAllServers(query: trimmed)
                guard !Task.isCancelled else { return }
                results = response
            } catch {
                guard !Task.isCancelled else { return }
                searchError = error.userFacingMessage
            }
            isSearching = false
        }
    }
}
