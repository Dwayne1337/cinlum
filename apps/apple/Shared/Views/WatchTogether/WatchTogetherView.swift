import SwiftUI

struct WatchTogetherView: View {
    @Environment(\.playbackScene) private var scene
    @EnvironmentObject private var appState: AppState
    @State private var displayName = ""
    @State private var showRoomCode = false
    @State private var joinCode = ""
    @State private var sharedControl = false
    @State private var recentRooms: [RecentWatchRoom] = []
    @State private var errorMessage: String?
    @State private var isBusy = false

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var surfaceColor: Color {
        CinlumTheme.surface(for: appState.settings.themeMode)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                if let room = appState.watchTogetherState, room.isConnected {
                    activeRoomView(room)
                } else {
                    lobbyView
                }

                if let err = errorMessage {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                        Text(err).font(.callout).foregroundStyle(.red)
                    }
                    .padding(12)
                    .background(.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
                }
            }
            .frame(maxWidth: CinlumLayout.tv(860, 1560), alignment: .leading)
            .padding(CinlumLayout.inset)
            .frame(maxWidth: .infinity, alignment: .center)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .cinlumPageTitle("Watch Together")
        .onAppear {
            if displayName.isEmpty {
                displayName = appState.activeProfile?.name ?? PlatformDevice.defaultDisplayName
            }
            loadRecentRooms()
        }
        .onChange(of: appState.profileRevision) { _, _ in
            isBusy = false
            errorMessage = nil
            displayName = appState.activeProfile?.name ?? PlatformDevice.defaultDisplayName
            loadRecentRooms()
        }
    }

    // MARK: - Lobby (Create / Join / Recent Rooms)

    private var lobbyView: some View {
        VStack(alignment: .leading, spacing: 22) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Open Watch Party")
                    .font(.system(size: CinlumLayout.tv(26, 46), weight: .bold, design: .rounded))
                Text("Watch movies and shows in sync with friends on Cinlum or any Open Watch Party app. Everyone streams from their own server.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }

            CinlumLayout.adaptiveRow(spacing: CinlumLayout.tv(18, 44)) {
                CinlumCardBox(title: "Host a Room") {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Automatically picks the fastest public Open Watch Party relay (NA, EU, Asia) or your custom relay.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        TextField("Your Display Name", text: $displayName)
                            .cinlumFieldStyle()
                        Toggle("Allow Everyone to Control Playback", isOn: $sharedControl)
                        Button {
                            createRoom()
                        } label: {
                            Label(isBusy ? "Connecting..." : "Create Watch Party", systemImage: "plus.circle.fill")
                                .frame(maxWidth: .infinity)
                        }
                        .cinlumProminent()
                        .cinlumControlTint(accentColor)
                        .disabled(isBusy)
                    }
                    .padding(8)
                }

                CinlumCardBox(title: "Join a Room") {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Enter a 6-character code (like K7M-Q2X) shared by a friend on Cinlum or Open Watch Party.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        TextField("Your Display Name", text: $displayName)
                            .cinlumFieldStyle()
                        TextField("Room Code (e.g. K7M-Q2X)", text: $joinCode)
                            .cinlumFieldStyle()
                            .font(.system(.body, design: .monospaced))
                        Button {
                            joinRoom(code: joinCode, createIfMissing: false)
                        } label: {
                            Label(isBusy ? "Joining..." : "Join Room", systemImage: "person.badge.plus")
                                .frame(maxWidth: .infinity)
                        }
                        .cinlumProminent()
                        .disabled(isBusy || joinCode.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                    .padding(8)
                }
            }

            if !recentRooms.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text("RECENT ROOMS")
                        .font(.system(size: CinlumLayout.tv(11, 24), weight: .bold))
                        .foregroundStyle(.secondary)

                    VStack(spacing: 8) {
                        ForEach(recentRooms, id: \.self) { recent in
                            HStack(spacing: 14) {
                                Text(recent.formattedCode)
                                    .font(.system(size: CinlumLayout.tv(15, 30), weight: .bold, design: .monospaced))
                                    .foregroundStyle(accentColor)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(recent.lastTitle ?? "Watch Party Room")
                                        .font(.subheadline.weight(.medium))
                                    Text("Rejoin or re-open this code")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button("Rejoin") {
                                    joinRoom(code: recent.code, createIfMissing: true, relay: recent.relayUrl)
                                }
                                .buttonStyle(.bordered)
                                .disabled(isBusy)

                                Button(role: .destructive) {
                                    do {
                                        try appState.engine.wtRemoveRecentRoom(code: recent.code, relayUrl: recent.relayUrl)
                                        errorMessage = nil
                                        loadRecentRooms()
                                    } catch { errorMessage = error.userFacingMessage }
                                } label: {
                                    Image(systemName: "xmark")
                                        .foregroundStyle(.secondary)
                                }
                                .buttonStyle(.plain)
                            }
                            .padding(12)
                            .background(surfaceColor, in: RoundedRectangle(cornerRadius: 12))
                            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.white.opacity(0.07)))
                        }
                    }
                }
            }
        }
    }

    // MARK: - Active Room

    private func activeRoomView(_ room: WatchTogetherRoomState) -> some View {
        VStack(alignment: .leading, spacing: 20) {
            // Header card
            CinlumLayout.adaptiveRow(spacing: 16) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Circle().fill(.green).frame(width: 8, height: 8)
                        Text("Open Watch Party • \(room.relayName)")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.green)
                        if let rtt = room.rttMs {
                            BadgePill(text: "\(rtt) ms", tint: .white.opacity(0.14))
                        }
                        BadgePill(text: room.phase.uppercased(), tint: room.isPlaying ? .indigo : .white.opacity(0.18))
                    }

                    HStack(spacing: 12) {
                        Text(room.formattedCode)
                            .font(.system(size: CinlumLayout.tv(32, 54), weight: .heavy, design: .monospaced))
                        if PlatformPasteboard.isSupported {
                            Button("Copy Code", systemImage: "doc.on.doc") {
                                PlatformPasteboard.copy(room.formattedCode)
                            }
                            .buttonStyle(.bordered)
                        } else {
                            Button("Show Code", systemImage: "qrcode") { showRoomCode = true }
                                .sheet(isPresented: $showRoomCode) {
                                    DeepLinkQRSheet(title: "Watch Together Room Code", link: room.formattedCode)
                                }
                        }
                    }
                }

                Spacer()

                HStack(spacing: 10) {
                    if room.isHost {
                        Button(room.isLocked ? "Unlock" : "Lock", systemImage: room.isLocked ? "lock.fill" : "lock.open") {
                            appState.engine.wtToggleLock(locked: !room.isLocked)
                        }
                        .buttonStyle(.bordered)

                        Button("End Party", role: .destructive) {
                            appState.engine.wtEndRoom()
                            appState.stopWatchTogetherPolling()
                            loadRecentRooms()
                        }
                        .buttonStyle(.bordered)
                    }

                    Button("Leave", role: .destructive) {
                        appState.engine.wtLeaveRoom()
                        appState.stopWatchTogetherPolling()
                        loadRecentRooms()
                    }
                    .buttonStyle(.bordered)
                }
            }
            .padding(20)
            .background(surfaceColor, in: RoundedRectangle(cornerRadius: 16))
            .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(.white.opacity(0.08)))

            // Now Watching in Room
            if let title = room.currentTitle {
                HStack(spacing: 16) {
                    Image(systemName: "film.fill")
                        .font(.title2)
                        .foregroundStyle(accentColor)
                        .frame(width: 44, height: 44)
                        .background(accentColor.opacity(0.16), in: RoundedRectangle(cornerRadius: 10))

                    VStack(alignment: .leading, spacing: 3) {
                        Text("Now Watching in Room").font(.caption).foregroundStyle(.secondary)
                        Text(title).font(.headline)
                        Text("\(formatDurationMs(room.positionMs)) / \(formatDurationMs(room.currentDurationMs)) • \(String(format: "%.2gx", room.playbackRate))")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                    Spacer()

                    Button("Play My Copy", systemImage: "play.fill") {
                        Task { await appState.openRoomMedia(room, scene: scene) }
                    }
                    .cinlumProminent()
                    .cinlumControlTint(accentColor)

                    if room.isHost {
                        Button("Stop Media") {
                            appState.engine.wtClearMedia()
                        }
                        .buttonStyle(.bordered)
                    }
                }
                .padding(16)
                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
            } else {
                HStack(spacing: 12) {
                    Image(systemName: "play.tv").foregroundStyle(.secondary)
                    Text(room.isHost ? "Play any movie or episode from your library to share it with the room." : "Waiting for the host to start a movie or episode...")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
            }

            // Host Control Mode & Personal Offset
            HStack(spacing: 16) {
                if room.isHost {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Playback Control").font(.subheadline.weight(.semibold))
                            Text(room.sharedControl ? "Everyone can play, pause & seek" : "Only host can control playback")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Toggle("", isOn: Binding(
                            get: { room.sharedControl },
                            set: { appState.engine.wtSetSharedControl(everyone: $0) }
                        ))
                        .labelsHidden()
                    }
                    .padding(14)
                    .background(surfaceColor, in: RoundedRectangle(cornerRadius: 12))
                }

                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("My Sync Offset").font(.subheadline.weight(.semibold))
                        Text("\(room.localOffsetMs >= 0 ? "+" : "")\(room.localOffsetMs) ms")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("-500") { adjustOffset(-500, in: room) }.buttonStyle(.bordered)
                    Button("0") { adjustOffset(nil, in: room) }.buttonStyle(.bordered)
                    Button("+500") { adjustOffset(500, in: room) }.buttonStyle(.bordered)
                }
                .padding(14)
                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 12))
            }

            // Participants
            VStack(alignment: .leading, spacing: 10) {
                Text("PARTICIPANTS (\(room.participants.count))")
                    .font(.system(size: CinlumLayout.tv(11, 24), weight: .bold))
                    .foregroundStyle(.secondary)

                VStack(spacing: 8) {
                    ForEach(room.participants, id: \.peerId) { p in
                        HStack(spacing: 12) {
                            Image(systemName: p.isHost ? "crown.fill" : "person.fill")
                                .foregroundStyle(p.isHost ? .yellow : .secondary)
                                .frame(width: 22)

                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(p.displayName).fontWeight(.semibold)
                                    if p.peerId == room.selfPeerId {
                                        BadgePill(text: "YOU", tint: accentColor.opacity(0.8))
                                    }
                                    if p.isHost {
                                        BadgePill(text: "HOST", tint: .orange)
                                    }
                                    if !p.client.isEmpty {
                                        Text(p.client).font(.caption2).foregroundStyle(.secondary)
                                    }
                                }
                                HStack(spacing: 8) {
                                    Text(p.isConnected ? p.playerState.capitalized : "Reconnecting")
                                        .font(.caption)
                                        .foregroundStyle(p.isReady ? .green : .secondary)
                                    if let ms = p.matchState {
                                        Text("• \(ms.capitalized)").font(.caption).foregroundStyle(.secondary)
                                    }
                                    if p.offsetMs != 0 {
                                        Text("• \(p.offsetMs > 0 ? "+" : "")\(p.offsetMs)ms").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                    }
                                }
                            }

                            Spacer()

                            if room.isHost && !p.isHost {
                                Button("Make Host") {
                                    appState.engine.wtTransferHost(targetPeerId: p.peerId)
                                }
                                .buttonStyle(.bordered)

                                Button("Kick", role: .destructive) {
                                    appState.engine.wtKickParticipant(targetPeerId: p.peerId)
                                }
                                .buttonStyle(.bordered)
                            }
                        }
                        .padding(12)
                        .background(surfaceColor, in: RoundedRectangle(cornerRadius: 12))
                        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.white.opacity(0.06)))
                    }
                }
            }
        }
    }

    private func adjustOffset(_ delta: Int64?, in displayedRoom: WatchTogetherRoomState) {
        guard let current = appState.engine.wtState(), RoomEpoch(displayedRoom).isCurrent(current) else { return }
        appState.engine.wtSetOffset(offsetMs: delta.map { current.localOffsetMs + $0 } ?? 0)
        appState.watchTogetherState = appState.engine.wtState()
    }

    private func loadRecentRooms() {
        recentRooms = (try? appState.engine.wtListRecentRooms()) ?? []
    }

    private func createRoom() {
        isBusy = true
        errorMessage = nil
        let revision = appState.profileRevision
        Task {
            defer { if revision == appState.profileRevision { isBusy = false } }
            do {
                let state = try await appState.engine.wtCreateRoom(
                    displayName: displayName.isEmpty ? "Host" : displayName,
                    sharedControl: sharedControl
                )
                guard revision == appState.profileRevision else { return }
                appState.watchTogetherState = state
                appState.startWatchTogetherPolling()
                loadRecentRooms()
            } catch {
                guard revision == appState.profileRevision else { return }
                errorMessage = error.userFacingMessage
            }
        }
    }

    private func joinRoom(code: String, createIfMissing: Bool, relay: String? = nil) {
        isBusy = true
        errorMessage = nil
        let revision = appState.profileRevision
        Task {
            defer { if revision == appState.profileRevision { isBusy = false } }
            do {
                let name = displayName.isEmpty ? "Guest" : displayName
                let state: WatchTogetherRoomState
                if let relay {
                    state = try await appState.engine.wtRejoinRoom(roomCode: code, relayUrl: relay, displayName: name,
                                                                   createIfMissing: createIfMissing)
                } else {
                    state = try await appState.engine.wtJoinRoom(roomCode: code, displayName: name, createIfMissing: createIfMissing)
                }
                guard revision == appState.profileRevision else { return }
                appState.watchTogetherState = state
                appState.startWatchTogetherPolling()
                loadRecentRooms()
            } catch {
                guard revision == appState.profileRevision else { return }
                errorMessage = error.userFacingMessage
            }
        }
    }
}
