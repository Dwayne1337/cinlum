import SwiftUI

struct DownloadsView: View {
    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    @State private var syncMessage: String?
    @State private var syncing = false
    @State private var restartTarget: DownloadItem?

    private func resume(_ row: DownloadItem, restart: Bool = false) {
        guard appState.beginDownloadAction(row) else { return }
        let revision = appState.profileRevision
        Task {
            defer { appState.finishDownloadAction(row) }
            guard revision == appState.profileRevision else { return }
            do {
                if restart {
                    _ = try await appState.engine.restartDownload(downloadId: row.id)
                } else {
                    _ = try await appState.engine.resumeDownload(downloadId: row.id)
                }
                guard revision == appState.profileRevision else { return }
                appState.downloads = try appState.engine.listDownloads()
            } catch {
                if revision == appState.profileRevision { appState.errorBanner = error.userFacingMessage }
            }
        }
    }

    private func syncWatchState() {
        guard !syncing, let profile = appState.activeProfile?.id else { return }
        syncing = true
        let revision = appState.profileRevision
        Task {
            defer { syncing = false }
            do {
                let count = try await appState.engine.syncOfflineWatchStatesForProfile(profileId: profile)
                guard revision == appState.profileRevision else { return }
                syncMessage = count == 0 ? "No updates acknowledged. Pending changes will retry when connected."
                    : "Synced \(count) watch updates. Any remaining changes will retry."
            } catch { if revision == appState.profileRevision { syncMessage = error.userFacingMessage } }
        }
    }

    @State private var selectedTab = 0

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var surfaceColor: Color {
        CinlumTheme.surface(for: appState.settings.themeMode)
    }

    var body: some View {
        VStack(spacing: 0) {
            #if os(iOS)
            Picker("Downloads", selection: $selectedTab) {
                Text("Downloads (\(appState.downloads.count))").tag(0)
                Text("Sync Rules (\(appState.syncRules.count))").tag(1)
            }
            .pickerStyle(.segmented).padding(.horizontal, 20).padding(.vertical, 12)
            #else
            HStack(spacing: 12) {
                Text("Downloads & Offline")
                    .font(.system(size: 20, weight: .bold, design: .rounded))

                Spacer()

                HStack(spacing: 6) {
                    tabPill("Downloads (\(appState.downloads.count))", active: selectedTab == 0) { selectedTab = 0 }
                    tabPill("Sync Rules (\(appState.syncRules.count))", active: selectedTab == 1) { selectedTab = 1 }
                }

                Button {
                    syncWatchState()
                } label: {
                    Label("Sync Watch State", systemImage: "arrow.triangle.2.circlepath")
                        .font(.system(size: 12.5, weight: .medium))
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(surfaceColor, in: Capsule())
                        .overlay(Capsule().strokeBorder(.white.opacity(0.08), lineWidth: 1))
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, CinlumLayout.inset)
            .padding(.vertical, 14)

            #endif
            Divider().opacity(0.25)
            if let syncMessage { Text(syncMessage).padding() }

            if selectedTab == 0 {
                if appState.downloads.isEmpty {
                    ContentUnavailableView(
                        "No Offline Downloads",
                        systemImage: "arrow.down.circle",
                        description: Text("Download movies, episodes, or albums from any detail page to watch or listen offline.")
                    )
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        VStack(spacing: 10) {
                            ForEach(appState.downloads, id: \.id) { dl in
                                HStack(spacing: 14) {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(dl.title).font(.headline)
                                        HStack(spacing: 8) {
                                            Text(String(describing: dl.status).capitalized)
                                                .font(.caption.bold())
                                                .foregroundStyle(dl.status == .completed ? .green : .secondary)
                                            if dl.totalBytes > 0 {
                                                Text("\(formatBytes(dl.downloadedBytes)) / \(formatBytes(dl.totalBytes))")
                                                    .font(.caption)
                                                    .foregroundStyle(.secondary)
                                            }
                                        }
                                        if dl.canPause {
                                            ProgressView(value: dl.progress).frame(maxWidth: 280)
                                        }
                                        if let err = dl.errorMessage {
                                            Text(err).font(.caption).foregroundStyle(.red)
                                        }
                                    }
                                    Spacer()
                                    if dl.status == .completed {
                                        Button("Play Offline", systemImage: "play.fill") {
                                            Task { await appState.launchPlayback(serverId: dl.serverId, itemId: dl.itemId, downloadID: dl.id, scene: scene) }
                                        }
                                        .cinlumProminent()
                                        .tint(accentColor)
                                    } else if dl.canResume {
                                        VStack {
                                            Button(dl.status == .failed ? "Retry" : "Resume") { resume(dl) }
                                            Button("Restart…") { restartTarget = dl }
                                        }
                                        .disabled(appState.pendingDownloads.contains(dl.id))
                                    } else if dl.canPause {
                                        Button("Pause") {
                                            appState.engine.pauseDownload(downloadId: dl.id)
                                            appState.refreshLocalState()
                                        }
                                        .buttonStyle(.bordered)
                                    }
                                    Button(role: .destructive) {
                                        guard !appState.pendingDownloads.contains(dl.id) else { return }
                                        do { try appState.engine.deleteDownload(downloadId: dl.id) }
                                        catch { appState.errorBanner = error.userFacingMessage }
                                        appState.refreshLocalState()
                                    } label: {
                                        Image(systemName: "trash")
                                            .foregroundStyle(.red.opacity(0.85))
                                            .padding(8)
                                            .background(.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                                    }
                                    .buttonStyle(.plain)
                                    .disabled(appState.pendingDownloads.contains(dl.id))
                                }
                                .padding(14)
                                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
                            }
                        }
                        .padding(28)
                    }
                }
            } else {
                Text("Saved rules do not download episodes yet.").foregroundStyle(.secondary)
                if appState.syncRules.isEmpty {
                    ContentUnavailableView(
                        "No Sync Rules",
                        systemImage: "arrow.triangle.2.circlepath.circle",
                        description: Text("Save sync rules from any TV show's detail page.")
                    )
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        VStack(spacing: 10) {
                            ForEach(appState.syncRules, id: \.id) { rule in
                                HStack {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(rule.title).font(.headline)
                                        Text("Keep \(rule.keepUnwatchedCount) unwatched • Specials: \(rule.includeSpecials ? "Included" : "Excluded")")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Button(role: .destructive) {
                                        do {
                                            try appState.engine.removeSyncRule(ruleId: rule.id)
                                            appState.refreshLocalState()
                                        } catch { appState.errorBanner = error.userFacingMessage }
                                    } label: {
                                        Image(systemName: "trash")
                                            .foregroundStyle(.red.opacity(0.85))
                                            .padding(8)
                                            .background(.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                                    }
                                    .buttonStyle(.plain)
                                }
                                .padding(14)
                                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
                            }
                        }
                        .padding(28)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        #if os(iOS)
        .navigationTitle("Downloads")
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                Button("Sync Watch State", systemImage: "arrow.triangle.2.circlepath") {
                    syncWatchState()
                }
            }
        }
        #endif
        .confirmationDialog("Restart download from zero?", isPresented: Binding(
            get: { restartTarget != nil }, set: { if !$0 { restartTarget = nil } }
        ), titleVisibility: .visible, presenting: restartTarget) { row in
            Button("Restart from Zero", role: .destructive) { resume(row, restart: true) }
            Button("Cancel", role: .cancel) {}
        } message: { row in
            Text("Restarting \(row.title) discards the partial download and downloads the entire file again.")
        }
        .onChange(of: appState.profileRevision) { _, _ in
            restartTarget = nil
            syncMessage = nil
        }
        .onAppear { appState.refreshLocalState() }
        .task(id: appState.downloads.contains(where: \.canPause)) {
            while appState.downloads.contains(where: \.canPause) {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                guard !Task.isCancelled else { return }
                appState.refreshDownloads()
            }
        }
    }

    private func tabPill(_ title: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 12.5, weight: active ? .semibold : .medium))
                .foregroundStyle(active ? .black : .secondary)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(active ? accentColor : surfaceColor, in: Capsule())
                .overlay(Capsule().strokeBorder(active ? .clear : .white.opacity(0.08), lineWidth: 1))
        }
        .buttonStyle(.plain)
    }
}
