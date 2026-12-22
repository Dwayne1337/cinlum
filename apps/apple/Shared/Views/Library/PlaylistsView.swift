import SwiftUI

struct PlaylistsView: View {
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
        .cinlumPageTitle("Playlists")
        .task(id: appState.profileRevision) { await load() }
        #if os(iOS)
        .refreshable { await load() }
        #endif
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
