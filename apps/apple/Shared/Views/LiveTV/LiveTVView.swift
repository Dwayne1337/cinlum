import SwiftUI

struct LiveTVView: View {
    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    @State private var selectedTab = 0
    @State private var favoritesOnly = false

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var surfaceColor: Color {
        CinlumTheme.surface(for: appState.settings.themeMode)
    }

    private var filteredChannels: [LiveTvChannel] {
        favoritesOnly ? appState.liveChannels.filter(\.isFavorite) : appState.liveChannels
    }

    var body: some View {
        VStack(spacing: 0) {
            #if os(iOS)
            Picker("Live TV & DVR", selection: $selectedTab) {
                Text("Channels").tag(0)
                Text("DVR (\(appState.dvr.recordings.count))").tag(1)
            }
            .pickerStyle(.segmented).padding(.horizontal, 20).padding(.vertical, 12)
            #else
            HStack(spacing: 12) {
                Text("Live TV & DVR")
                    .cinlumText(.page)

                Spacer()

                HStack(spacing: CinlumLayout.tv(6, 24)) {
                    tabPill("Channels", active: selectedTab == 0) { selectedTab = 0 }
                    tabPill("DVR (\(appState.dvr.recordings.count))", active: selectedTab == 1) { selectedTab = 1 }
                }

                if selectedTab == 0 {
                    tabPill("Favorites", active: favoritesOnly) { favoritesOnly.toggle() }
                }

                Button {
                    Task { await appState.refreshLiveTV() }
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: CinlumLayout.tv(12, 26), weight: .semibold))
                        .frame(width: CinlumLayout.tv(28, 60), height: CinlumLayout.tv(28, 60))
                        #if !os(tvOS)
                        .background(surfaceColor, in: Circle())
                        #endif
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, CinlumLayout.inset)
            .padding(.vertical, 14)

            #endif
            Divider().opacity(0.25)

            if selectedTab == 0 {
                if appState.incompleteLineup {
                    Text("Some channel lists could not be refreshed. Previously loaded channels may be out of date.")
                    Button("Retry") { Task { await appState.refreshLiveTV() } }
                }
                if favoritesOnly && filteredChannels.isEmpty && !appState.liveChannels.isEmpty {
                    ContentUnavailableView("No Favorite Channels", systemImage: "star")
                    Button("Show All Channels") { favoritesOnly = false }
                } else if appState.waitingForLineup {
                    ProgressView("Loading channels…")
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if filteredChannels.isEmpty && !appState.incompleteLineup {
                    ContentUnavailableView(
                        "No Live TV Channels",
                        systemImage: "tv.and.mediabox",
                        description: Text("Connect a Plex, Jellyfin, or Emby server with Live TV & DVR configured.")
                    )
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: CinlumLayout.tv(280, 500)), spacing: 16)], spacing: 16) {
                            ForEach(filteredChannels, id: \.scopedID) { ch in
                                HStack(spacing: 14) {
                                    Group {
                                        if let thumb = ch.thumbUrl, let url = URL(string: thumb) {
                                            AsyncImage(url: url) { img in
                                                img.resizable().aspectRatio(contentMode: .fit)
                                            } placeholder: {
                                                Color.gray.opacity(0.2)
                                            }
                                        } else {
                                            Image(systemName: "tv").font(.title2).foregroundStyle(.secondary)
                                        }
                                    }
                                    .frame(width: CinlumLayout.tv(56, 96), height: CinlumLayout.tv(56, 96))
                                    .background(.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))

                                    VStack(alignment: .leading, spacing: 4) {
                                        HStack(spacing: CinlumLayout.tv(6, 24)) {
                                            Text(ch.number).font(.caption.bold()).foregroundStyle(accentColor)
                                            Text(ch.name).font(.headline).lineLimit(1)
                                        }
                                        if let prog = ch.currentProgram {
                                            Text(prog.title).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                                        } else {
                                            Text(ch.serverName).font(.caption).foregroundStyle(.secondary)
                                        }
                                    }
                                    Spacer()
                                    Button {
                                        Task { await appState.tune(ch, scene: scene) }
                                    } label: {
                                        Image(systemName: "play.fill")
                                            .padding(10)
                                            .background(.white, in: Circle())
                                            .foregroundStyle(.black)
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
            } else {
                if appState.dvr.failed {
                    Text("Some recording schedules could not be refreshed.")
                    Button("Retry") { Task { await appState.refreshLiveTV() } }
                        .disabled(appState.refreshingLiveTV)
                }
                if !appState.dvr.loaded || (appState.refreshingLiveTV && appState.dvr.recordings.isEmpty) {
                    ProgressView("Loading recordings…")
                } else if appState.dvr.recordings.isEmpty && !appState.dvr.failed {
                    ContentUnavailableView(
                        "No Scheduled Recordings",
                        systemImage: "record.circle",
                        description: Text("Your scheduled DVR recordings and series rules will appear here.")
                    )
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        VStack(spacing: 10) {
                            ForEach(appState.dvr.recordings, id: \.scopedID) { rec in
                                HStack(spacing: 12) {
                                    Image(systemName: "record.circle.fill").foregroundStyle(.red)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(rec.title).fontWeight(.semibold)
                                        if appState.dvr.staleServers.contains(rec.serverId) {
                                            Label("May be out of date", systemImage: "clock.badge.exclamationmark")
                                                .font(.caption)
                                        }
                                        Text("\(rec.channelName) • \(rec.status.capitalized)")
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                }
                                .padding(14)
                                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 12))
                                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.white.opacity(0.07)))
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
        .navigationTitle("Live TV & DVR")
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if selectedTab == 0 {
                    Button("Favorites", systemImage: favoritesOnly ? "star.fill" : "star") { favoritesOnly.toggle() }
                }
                Button("Refresh", systemImage: "arrow.clockwise") { Task { await appState.refreshLiveTV() } }
            }
        }
        #endif
        .task { await appState.refreshLiveTV() }
    }

    private func tabPill(_ title: String, active: Bool, action: @escaping () -> Void) -> some View {
        #if os(tvOS)
        Button(action: action) {
            if active { Label(title, systemImage: "checkmark") } else { Text(title) }
        }
        .buttonStyle(.bordered)
        #else
        Button(action: action) {
            Text(title)
                .font(.system(size: CinlumLayout.tv(12.5, 28), weight: active ? .semibold : .medium))
                .foregroundStyle(active ? .black : .secondary)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(active ? accentColor : surfaceColor, in: Capsule())
                .overlay(Capsule().strokeBorder(active ? .clear : .white.opacity(0.08), lineWidth: 1))
        }
        .buttonStyle(.plain)
        #endif
    }
}
