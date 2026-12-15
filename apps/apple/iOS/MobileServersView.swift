import SwiftUI

struct MobileServersView: View {
    @EnvironmentObject private var appState: AppState
    @State private var removing: ServerConnection?

    var body: some View {
        List {
            Button { appState.showAddServerSheet = true } label: {
                Label("Add Server", systemImage: "plus.circle.fill")
            }
            if !appState.plexAccounts.isEmpty {
                Section("Linked Plex accounts") {
                    ForEach(appState.plexAccounts, id: \.id) { account in
                        Button {
                            appState.editingPlexAccount = account
                            appState.showAddServerSheet = true
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(account.accountName).font(.headline).foregroundStyle(.primary)
                                Text("Plex profile · \(account.memberName)").font(.subheadline)
                            }
                        }
                    }
                }
            }
            ForEach(appState.servers) { server in
                Section {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(appState.sourceName(server.id, fallback: server.name)).font(.headline)
                        Text(appState.serverStatus(server)).font(.subheadline).foregroundStyle(.secondary)
                        Text(server.baseUrl).font(.caption.monospaced()).foregroundStyle(.secondary)
                    }.padding(.vertical, 4)
                    if appState.canManageServer(server.id) {
                        NavigationLink { AdminDashboardView(selectedServerId: server.id) } label: {
                            Label("Server Controls", systemImage: "slider.horizontal.3")
                        }
                    }
                    Button(role: .destructive) { removing = server } label: {
                        Label("Disconnect", systemImage: "minus.circle")
                    }
                } header: { Text(String(describing: server.serverType)) }
            }
        }
        .navigationTitle("Servers").navigationBarTitleDisplayMode(.inline)
        .confirmationDialog("Disconnect this server?", isPresented: Binding(
            get: { removing != nil }, set: { if !$0 { removing = nil } }),
            titleVisibility: .visible, presenting: removing) { server in
            Button("Disconnect \(server.name)", role: .destructive) {
                do {
                    try appState.engine.removeServer(serverId: server.id)
                    appState.refreshLocalState()
                    Task { await appState.refreshAll() }
                } catch { appState.errorBanner = error.userFacingMessage }
            }
        }
    }
}
