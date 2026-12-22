import SwiftUI

struct ExploreView: View {
    @EnvironmentObject private var appState: AppState
    @State private var searchQuery = ""
    @State private var searchResults: [CatalogItem] = []
    @State private var searchID = UUID()
    @State private var searchRevision: UUID?
    @State private var loadedRevision: UUID?
    @State private var searchMessage: String?
    private var configured: Bool {
        !appState.seerrNeedsSave && [appState.settings.seerrUrl, appState.settings.seerrApiKey].allSatisfy {
            !($0 ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }
    private struct RequestSelection: Identifiable {
        let item: CatalogItem
        let revision: UUID
        var id: CatalogCard.ID { CatalogCard(item: item).id }
    }
    @State private var selectedForRequest: RequestSelection?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                if configured {
                    CinlumSearchBar(
                        placeholder: "Search Seerr",
                        text: $searchQuery,
                        onSubmit: runCatalogSearch,
                        onClear: clearSearch
                    )
                    .padding(.horizontal, CinlumLayout.inset)
                    .padding(.top, 20)
                }

                if searchRevision == appState.seerrRevision, let searchMessage {
                    Text(searchMessage).padding(.horizontal, CinlumLayout.inset)
                }
                if searchRevision == appState.seerrRevision, !searchResults.isEmpty {
                    catalogRowView(title: "Catalog Search Results", items: searchResults)
                }

                if appState.exploreFailed {
                    VStack(alignment: .leading) {
                        Text("Some Explore catalogs could not be loaded.")
                        Button("Retry") { Task { await appState.refreshExplore() } }
                            .disabled(appState.isLoadingExplore)
                    }.padding(.horizontal, CinlumLayout.inset)
                }
                if appState.isLoadingExplore && appState.exploreResult?.rows.isEmpty != false {
                    ProgressView("Loading Explore catalogs…")
                        .frame(maxWidth: .infinity, minHeight: 300)
                } else if let result = appState.exploreResult {
                    if result.rows.isEmpty && !appState.exploreFailed {
                        if result.configured {
                            ContentUnavailableView("No Catalog Titles", systemImage: "safari")
                        } else {
                            ContentUnavailableView(
                                "Connect Services to Explore",
                                systemImage: "safari",
                                description: Text("Configure Plex, Trakt, AniList, or Seerr in Settings to browse catalogs.")
                            )
                        }
                    }
                    ForEach(result.rows, id: \.id) { row in
                        catalogRowView(title: row.title, items: row.items)
                    }
                }
            }
            .padding(.bottom, 40)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .cinlumPageTitle("Catalogs & Requests")
        .task(id: appState.seerrNeedsSave ? nil : appState.seerrRevision) {
            guard !appState.seerrNeedsSave else { return }
            // Settings saves each edit. Coalesce changes made in another window.
            if let loadedRevision, loadedRevision != appState.seerrRevision {
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
            }
            loadedRevision = appState.seerrRevision
            await appState.refreshExplore()
        }
        .onChange(of: appState.seerrRevision) { _, _ in
            clearSearch()
            selectedForRequest = nil
        }
        .onChange(of: searchQuery) { _, _ in clearSearch() }
        .onDisappear(perform: clearSearch)
        .sheet(item: $selectedForRequest) { card in
            SeerrRequestSheet(item: card.item, revision: card.revision)
        }
    }

    private func catalogRowView(title: String, items: [CatalogItem]) -> some View {
        let revision = appState.seerrRevision
        return VStack(alignment: .leading, spacing: 12) {
            Text(title).cinlumText(.section).padding(.horizontal, CinlumLayout.inset)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: CinlumLayout.tv(16, 36)) {
                    ForEach(items.map(CatalogCard.init)) { card in
                        let item = card.item
                        VStack(alignment: .leading, spacing: 6) {
                            ZStack(alignment: .topTrailing) {
                                Group {
                                    if let p = item.posterUrl, let url = URL(string: p) {
                                        AsyncImage(url: url) { img in
                                            img.resizable().aspectRatio(contentMode: .fill)
                                        } placeholder: {
                                            Color(white: 0.14)
                                        }
                                    } else {
                                        Color(white: 0.14)
                                            .overlay(Image(systemName: "film").foregroundStyle(.secondary))
                                    }
                                }
                                .frame(width: CinlumLayout.tv(158, 253), height: CinlumLayout.tv(237, 379))
                                .clipped()
                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .strokeBorder(.white.opacity(0.08), lineWidth: 0.75)
                                )

                                if let status = item.seerrStatus {
                                    BadgePill(text: status, tint: status == "Available" ? .green : .indigo)
                                        .padding(6)
                                }
                            }
                            Text(item.title).cinlumText(.poster).lineLimit(1)
                            HStack {
                                if let y = item.year { Text(String(y)).font(.caption).foregroundStyle(.secondary) }
                                Spacer()
                                if item.requestTMDBID != nil {
                                    Button(configured ? "Request" : "Set up Seerr") {
                                        guard revision == appState.seerrRevision else { return }
                                        if configured {
                                            selectedForRequest = RequestSelection(item: item, revision: revision)
                                        } else { appState.selection = .settings }
                                    }
                                        .font(.caption)
                                        .buttonStyle(.bordered)
                                }
                            }
                        }
                        .frame(width: CinlumLayout.tv(158, 253))
                    }
                }
                .padding(.horizontal, CinlumLayout.inset)
            }
        }
    }

    private func clearSearch() {
        searchID = UUID()
        searchRevision = nil
        searchResults = []
        searchMessage = nil
    }

    private func runCatalogSearch() {
        clearSearch()
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard configured, !query.isEmpty else { return }
        let request = searchID
        let revision = appState.seerrRevision
        searchRevision = revision
        searchMessage = "Searching…"
        Task {
            guard request == searchID, revision == appState.seerrRevision else { return }
            do {
                let rows = try await appState.engine.searchCatalog(query: query)
                guard request == searchID, revision == appState.seerrRevision else { return }
                searchResults = rows
                searchMessage = rows.isEmpty ? "No Seerr matches." : nil
            } catch {
                guard request == searchID, revision == appState.seerrRevision else { return }
                searchMessage = "Search failed: \(error.userFacingMessage)"
            }
        }
    }
}

struct SeerrRequestSheet: View {
    let item: CatalogItem
    let revision: UUID
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss
    @State private var is4k = false
    @State private var seasonsText = "1"
    @State private var statusMessage: String?
    @State private var submitting = false
    @State private var submitted = false

    private var target: SeerrTarget? {
        guard revision == appState.seerrRevision, !appState.seerrNeedsSave, let tmdb = item.requestTMDBID else { return nil }
        guard let profile = appState.activeProfile?.id else { return nil }
        return SeerrTarget(profile: profile,
                           settings: appState.settings,
                           type: item.mediaType, tmdb: tmdb)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Request on Seerr").font(.title3.bold())
            Text(item.title).font(.headline)
            Toggle("Request in 4K", isOn: $is4k)
            if item.mediaType == .show {
                TextField("Seasons (comma-separated, e.g. 1,2)", text: $seasonsText)
                    .cinlumFieldStyle()
            }
            if let statusMessage {
                Text(statusMessage).font(.caption).foregroundStyle(submitted ? Color.green : Color.red)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Submit Request") {
                    guard !submitting, !submitted else { return }
                    guard let target else {
                        statusMessage = "This item has no valid TMDB ID."
                        return
                    }
                    guard let seasons = item.mediaType == .show ? RequestSeasons.parse(seasonsText) : [] else {
                        statusMessage = "Enter every season as a number separated by commas."
                        return
                    }
                    let request = ConfirmedSeerrRequest(target: target, settings: appState.settings,
                                                        is4k: is4k, seasons: seasons)
                    guard appState.beginSeerrRequest(target) else { return }
                    submitting = true
                    statusMessage = nil
                    Task {
                        defer {
                            appState.finishSeerrRequest(target)
                            submitting = false
                        }
                        guard self.target == target else { return }
                        do {
                            try await request.send(using: appState.engine)
                            guard self.target == target else { return }
                            submitted = true
                            statusMessage = "Request submitted!"
                            try? await Task.sleep(nanoseconds: 800_000_000)
                            if self.target == target { dismiss() }
                        } catch {
                            guard self.target == target else { return }
                            statusMessage = "Failed: \(error.userFacingMessage)"
                        }
                    }
                }
                .cinlumProminent()
                .disabled(submitting || submitted || target.map { appState.pendingRequests.contains($0.reservation) } == true)
            }
        }
        .padding(22)
        .cinlumSheetSize(width: CinlumLayout.tv(400, 1000))
    }
}

struct WatchlistView: View {
    @EnvironmentObject private var appState: AppState
    @State private var removing = Set<String>()
    @State private var filter: MediaType?

    private var titles: [CatalogItem] {
        appState.exploreResult?.rows.first { $0.id == "plex-watchlist" }?.items ?? []
    }

    var body: some View {
        Group {
            if !appState.servers.contains(where: { $0.serverType == .plex }) {
                ContentUnavailableView {
                    Label("Connect Plex", systemImage: "bookmark")
                } description: {
                    Text("Connect a Plex account to see its watchlist.")
                } actions: {
                    Button("Add server") { appState.showAddServerSheet = true }
                }
            } else if appState.isLoadingExplore && titles.isEmpty {
                ProgressView("Loading watchlist…")
            } else if appState.exploreResult?.failedRowIds.contains("plex-watchlist") == true ||
                        (appState.exploreResult == nil && appState.exploreFailed) {
                ContentUnavailableView {
                    Label("Watchlist unavailable", systemImage: "wifi.exclamationmark")
                } actions: {
                    Button("Retry") { Task { await appState.refreshExplore() } }
                }
            } else if titles.isEmpty {
                ContentUnavailableView("Your watchlist is empty", systemImage: "bookmark",
                    description: Text("Use Add to Watchlist on a movie or series to save it here."))
            } else {
                let visible = titles.filter { filter == nil || $0.mediaType == filter }
                ScrollView {
                    LazyVStack(spacing: 12) {
                        HStack {
                            Text("\(visible.count) of \(titles.count) saved · Plex").foregroundStyle(.secondary)
                            Spacer()
                            Button {
                                Task { await appState.refreshExplore() }
                            } label: {
                                Image(systemName: "arrow.clockwise").frame(minWidth: 44, minHeight: 44)
                            }
                            .accessibilityLabel("Refresh watchlist")
                            .disabled(appState.isLoadingExplore)
                        }
                        Picker("Show", selection: $filter) {
                            Text("All").tag(MediaType?.none)
                            Text("Movies").tag(MediaType?.some(.movie))
                            Text("Shows").tag(MediaType?.some(.show))
                        }
                        .pickerStyle(.segmented)
                        if visible.isEmpty {
                            Text("No saved titles match this filter.").foregroundStyle(.secondary)
                        }
                        ForEach(visible.map(CatalogCard.init)) { card in
                            let item = card.item
                            HStack(spacing: 12) {
                                NavigationLink {
                                    SearchView(initialQuery: item.title)
                                } label: {
                                    HStack(spacing: 12) {
                                        AsyncImage(url: item.posterUrl.flatMap(URL.init(string:))) { image in
                                            image.resizable().scaledToFill()
                                        } placeholder: {
                                            Image(systemName: item.mediaType == .show ? "tv" : "film")
                                                .foregroundStyle(.secondary)
                                        }
                                        .frame(width: 56, height: 84)
                                        .background(.quaternary)
                                        .clipShape(RoundedRectangle(cornerRadius: 8))
                                        VStack(alignment: .leading, spacing: 5) {
                                            Text(item.title).font(.headline).lineLimit(2).foregroundStyle(.primary)
                                            HStack(spacing: 6) {
                                                Text(item.mediaType == .show ? "Series" : "Movie")
                                                if let year = item.year { Text(String(year)) }
                                            }.font(.caption).foregroundStyle(.secondary)
                                            Label("Find in libraries", systemImage: "magnifyingglass").font(.caption)
                                        }
                                        Spacer()
                                    }.contentShape(Rectangle())
                                }
                                Button {
                                    remove(item)
                                } label: {
                                    Image(systemName: "bookmark.slash").frame(minWidth: 44, minHeight: 44)
                                }
                                .accessibilityLabel("Remove \(item.title) from watchlist")
                                .disabled(removing.contains(item.id))
                            }
                            Divider()
                        }
                    }.padding(.horizontal, CinlumLayout.inset)
                }
                .refreshable { await appState.refreshExplore() }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .cinlumPageTitle("Watchlist")
        .task(id: appState.profileRevision) {
            if appState.servers.contains(where: { $0.serverType == .plex }) {
                await appState.refreshExplore()
            }
        }
    }

    private func remove(_ item: CatalogItem) {
        guard let profile = appState.activeProfile?.id, removing.insert(item.id).inserted else { return }
        let revision = appState.profileRevision
        Task {
            defer { removing.remove(item.id) }
            do {
                try await appState.engine.toggleWatchlistForProfile(profileId: profile, ratingKey: item.id, add: false)
                guard revision == appState.profileRevision else { return }
                await appState.refreshExplore()
            } catch {
                if revision == appState.profileRevision { appState.errorBanner = error.userFacingMessage }
            }
        }
    }
}
