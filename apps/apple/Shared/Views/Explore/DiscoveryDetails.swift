import SwiftUI

struct PeopleRow: View {
    let title: String
    let credits: [PersonCredit]
    let server: String?

    var body: some View {
        if !credits.isEmpty {
            DiscoveryRow(title: title) {
                ForEach(credits.indices, id: \.self) { index in
                    let person = credits[index]
                    NavigationLink {
                        PersonPage(person: person, server: server)
                    } label: {
                        VStack(spacing: 6) {
                            AsyncImage(url: person.thumbUrl.flatMap(URL.init(string:))) { image in
                                image.resizable().scaledToFill()
                            } placeholder: {
                                Circle().fill(.quaternary)
                                    .overlay(Image(systemName: "person.fill").foregroundStyle(.secondary))
                            }
                            .frame(width: CinlumLayout.tv(72, 142), height: CinlumLayout.tv(72, 142))
                            .clipShape(Circle())
                            Text(person.name).font(.caption.bold()).lineLimit(2)
                            if let role = person.role {
                                Text(role).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                            }
                        }
                        .frame(width: CinlumLayout.tv(104, 196))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }
}

struct CatalogPosterLink: View {
    let item: CatalogItem

    var body: some View {
        NavigationLink {
            CatalogTitlePage(seed: item)
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                AsyncImage(url: item.posterUrl.flatMap(URL.init(string:))) { image in
                    image.resizable().scaledToFill()
                } placeholder: {
                    Color(white: 0.14).overlay(Image(systemName: "film").foregroundStyle(.secondary))
                }
                .frame(width: CinlumLayout.tv(158, 253), height: CinlumLayout.tv(237, 379))
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(alignment: .topTrailing) {
                    if let status = item.seerrStatus {
                        BadgePill(text: status, tint: status == "Available" ? .green : .indigo).padding(6)
                    }
                }
                Text(item.title).cinlumText(.poster).lineLimit(1)
            }
            .frame(width: CinlumLayout.tv(158, 253), alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

private struct DiscoveryRow<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).cinlumText(.section).padding(.horizontal, CinlumLayout.inset)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: CinlumLayout.tv(16, 36)) { content() }
                    .padding(.horizontal, CinlumLayout.inset)
                    .padding(.vertical, CinlumLayout.tv(4, 18))
            }
        }
    }
}

private struct LibraryMatches: View {
    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    let title: String
    let items: [MediaItem]
    @State private var selected: MediaItem?

    var body: some View {
        if !items.isEmpty {
            DiscoveryRow(title: title) {
                ForEach(items, id: \.scopedID) { item in
                    MediaCardView(item: item, onTap: { selected = item }, onPlay: {
                        Task { await appState.playMedia(item, scene: scene) }
                    })
                }
            }
            .navigationDestination(item: $selected) { item in
                MediaDetailView(serverId: item.serverId, itemId: item.id, previewItem: item)
            }
        }
    }
}

private struct CatalogMatches: View {
    let title: String
    let items: [CatalogItem]

    var body: some View {
        if !items.isEmpty {
            DiscoveryRow(title: title) {
                ForEach(items.map(CatalogCard.init)) { card in CatalogPosterLink(item: card.item) }
            }
        }
    }
}

private struct DiscoveryPage<Value, Content: View>: View {
    @EnvironmentObject private var appState: AppState
    let title: String
    let fetch: (CinlumEngine) async throws -> Value
    @ViewBuilder let content: (Value) -> Content
    @State private var result: Value?
    @State private var failure: String?
    @State private var attempt = UUID()

    var body: some View {
        Group {
            if let result {
                ScrollView {
                    VStack(alignment: .leading, spacing: 24) { content(result) }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 16)
                }
            } else if let failure {
                ContentUnavailableView {
                    Label("Details unavailable", systemImage: "wifi.exclamationmark")
                } description: {
                    Text(failure)
                } actions: {
                    Button("Retry") { attempt = UUID() }
                }
            } else {
                ProgressView("Loading details…")
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .cinlumPageTitle(title)
        .task(id: attempt) {
            guard result == nil else { return }
            failure = nil
            let revision = appState.homeRevision
            do {
                let value = try await fetch(appState.engine)
                guard !Task.isCancelled, revision == appState.homeRevision else { return }
                result = value
            } catch {
                guard !Task.isCancelled, revision == appState.homeRevision else { return }
                failure = error.userFacingMessage
            }
        }
    }
}

private struct PersonPage: View {
    let person: PersonCredit
    let server: String?

    var body: some View {
        DiscoveryPage(title: person.name, fetch: { try await $0.getPersonDetail(serverId: server, person: person) }) { detail in
            VStack(alignment: .leading, spacing: 10) {
                let info = [detail.birthday, detail.birthplace].compactMap { $0 }
                if !info.isEmpty { Text(info.joined(separator: " · ")).foregroundStyle(.secondary) }
                if let biography = detail.biography { Text(biography) }
                if detail.libraryIncomplete {
                    Label("Some libraries could not be searched.", systemImage: "wifi.exclamationmark")
                } else if detail.movies.isEmpty && detail.shows.isEmpty && detail.knownFor.isEmpty {
                    Text("No matching titles in your libraries.").foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, CinlumLayout.inset)
            LibraryMatches(title: "Movies", items: detail.movies)
            LibraryMatches(title: "Shows", items: detail.shows)
            CatalogMatches(title: "Known for", items: detail.knownFor)
        }
    }
}

private struct CatalogTitlePage: View {
    @EnvironmentObject private var appState: AppState
    let seed: CatalogItem
    @State private var changing = false

    var body: some View {
        DiscoveryPage(title: seed.title, fetch: { try await $0.getCatalogDetail(seed: seed) }) { detail in
            let item = detail.item
            VStack(alignment: .leading, spacing: 12) {
                if let url = item.backdropUrl.flatMap(URL.init(string:)) {
                    AsyncImage(url: url) { image in
                        image.resizable().scaledToFit().clipShape(RoundedRectangle(cornerRadius: 12))
                    } placeholder: { EmptyView() }
                    .frame(maxHeight: CinlumLayout.tv(250, 400))
                }
                let info = [item.year.map(String.init)].compactMap { $0 } + detail.genres
                if !info.isEmpty { Text(info.joined(separator: " · ")).foregroundStyle(.secondary) }
                if let summary = item.summary { Text(summary) }
                if detail.metadataError != nil { Text("Some details could not be loaded.").foregroundStyle(.secondary) }
                if item.source == .plexDiscover {
                    if let saved = appState.exploreResult?.isSavedOnPlex(item.id) {
                        Button(saved ? "Remove from Watchlist" : "Add to Watchlist",
                               systemImage: saved ? "bookmark.slash" : "bookmark") {
                            changeWatchlist(item.id, add: !saved)
                        }
                        .disabled(changing || appState.isLoadingExplore)
                    } else {
                        Button("Refresh watchlist") { Task { await appState.refreshExplore() } }
                            .disabled(appState.isLoadingExplore)
                    }
                }
            }
            .padding(.horizontal, CinlumLayout.inset)
            LibraryMatches(title: "In your libraries", items: detail.localItems)
            PeopleRow(title: "Cast & Crew", credits: detail.cast, server: nil)
            CatalogMatches(title: "Recommendations", items: detail.recommendations)
        }
    }

    private func changeWatchlist(_ key: String, add: Bool) {
        guard !changing, let profile = appState.activeProfile?.id else { return }
        changing = true
        let revision = appState.profileRevision
        Task {
            defer { changing = false }
            do {
                try await appState.engine.toggleWatchlistForProfile(profileId: profile, ratingKey: key, add: add)
                guard revision == appState.profileRevision else { return }
                await appState.refreshExplore()
            } catch {
                if revision == appState.profileRevision { appState.errorBanner = error.userFacingMessage }
            }
        }
    }
}
