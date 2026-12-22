import SwiftUI

extension AdminDashboardSnapshot {
    var recentPlaysHeading: String {
        totalHistoryCount < 0 ? "Recent Plays" : "Recent Plays (\(totalHistoryCount.formatted()) total)"
    }

    func hasMaintenanceActivity(_ action: String) -> Bool {
        activities.contains {
            $0.title.lowercased().contains(action == "optimize" ? "optimiz" : "bundle")
        }
    }

    func pendingMaintenance(_ requests: [String: Date], now: Date = Date()) -> [String: Date] {
        guard activitiesLoaded else { return requests }
        // Plex may accept a command before it appears in the activity feed.
        return requests.filter { action, requested in
            now.timeIntervalSince(requested) < 10 || hasMaintenanceActivity(action)
        }
    }
}

enum AdminNotice: Equatable {
    case success(String)
    case warning(String)

    init?(creationError: Error) {
        switch creationError {
        case CinlumError.ManagedUserCreated, CinlumError.ManagedUserCreationUncertain:
            self = .warning(creationError.userFacingMessage)
        default: return nil
        }
    }

    var message: String {
        switch self {
        case .success(let message), .warning(let message): return message
        }
    }

    var isWarning: Bool {
        if case .warning = self { return true }
        return false
    }
}

struct AdminDashboardView: View {
    @EnvironmentObject private var appState: AppState
    let selectedServerId: String
    @State private var selectedTab: AdminTab = .nowPlaying
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var contentWidth: CGFloat = 0

    // A regular-width iPad window may only have a phone-sized detail column.
    private var narrow: Bool { contentWidth < 760 || typeSize.isAccessibilitySize }

    private func row<Content: View>(_ spacing: CGFloat = 12, @ViewBuilder content: () -> Content) -> some View {
        let layout = narrow ? AnyLayout(VStackLayout(alignment: .leading, spacing: spacing))
                            : AnyLayout(HStackLayout(spacing: spacing))
        return layout { content() }
    }
    @State private var snapshot: AdminDashboardSnapshot?
    @State private var refreshID = UUID()
    @State private var isLoading = false
    @State private var actionInProgress = false
    @State private var maintenanceRequestedAt: [String: Date] = [:]
    @State private var dashboardAvailable = false
    @State private var emptyTrashTarget: LibrarySection?
    @State private var statusBanner: AdminNotice?
    @State private var errorMessage: String?

    @State private var editingUser: AdminManagedUser?
    @State private var pinUser: AdminManagedUser?
    @State private var showCreateUserSheet = false
    @State private var terminateTarget: AdminActiveSession?
    @State private var terminateReason = "Stream stopped by server admin"
    @State private var deleteUserTarget: AdminManagedUser?

    enum AdminTab: String, CaseIterable, Identifiable {
        case nowPlaying = "Now Playing"
        case users = "Profiles & Access"
        case libraries = "Libraries"
        case history = "Watch History"
        var id: String { rawValue }
    }

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var surfaceColor: Color {
        CinlumTheme.surface(for: appState.settings.themeMode)
    }

    var body: some View {
        VStack(spacing: 0) {
            if appState.canManageServer(selectedServerId) {
                headerBar
                Divider().opacity(0.25)
            }

            if !appState.canManageServer(selectedServerId) {
                ContentUnavailableView(
                    "Controls unavailable",
                    systemImage: "shield.lefthalf.filled",
                    description: Text("This account cannot manage the selected server.")
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if isLoading && snapshot == nil {
                ProgressView("Loading server controls…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let snap = snapshot {
                ScrollView {
                    VStack(alignment: .leading, spacing: 22) {
                        if let banner = statusBanner {
                            let tint: Color = banner.isWarning ? .orange : .green
                            HStack(spacing: 8) {
                                Image(systemName: banner.isWarning ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                                    .foregroundStyle(tint)
                                Text(banner.message).font(.subheadline.weight(.medium))
                                Spacer()
                                Button { statusBanner = nil } label: {
                                    Image(systemName: "xmark").font(.caption).foregroundStyle(.secondary)
                                }
                                .buttonStyle(.plain)
                            }
                            .padding(12)
                            .background(tint.opacity(0.14), in: RoundedRectangle(cornerRadius: 10))
                        }

                        if !snap.activitiesLoaded || !dashboardAvailable {
                            Label("Server activity status is unavailable.", systemImage: "exclamationmark.triangle")
                                .font(.subheadline).foregroundStyle(.orange)
                        }

                        if let err = errorMessage {
                            HStack(spacing: 8) {
                                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                                Text(err).font(.subheadline).foregroundStyle(.red)
                                Spacer()
                            }
                            .padding(12)
                            .background(.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
                        }

                        if actionInProgress {
                            HStack(spacing: 10) {
                                ProgressView().controlSize(.small)
                                Text("Sending command to Plex…").font(.subheadline)
                            }
                        }
                        Group {
                            switch selectedTab {
                            case .nowPlaying: nowPlayingTab(snap)
                            case .users: usersTab(snap)
                            case .libraries: librariesTab(snap)
                            case .history: historyTab(snap)
                            }
                        }
                        .disabled(actionInProgress || !dashboardAvailable)
                    }
                    .frame(maxWidth: CinlumLayout.tv(1060, 1640), alignment: .leading)
                    .padding(narrow ? 16 : 28)
                    .frame(maxWidth: .infinity, alignment: .center)
                }
            } else {
                VStack(spacing: 14) {
                    Image(systemName: "wifi.exclamationmark").font(.system(size: 38)).foregroundStyle(.orange)
                    Text("Controls unavailable").font(.title3.bold())
                    Text(errorMessage ?? "The server could not be reached.")
                        .font(.subheadline).foregroundStyle(.secondary)
                        .multilineTextAlignment(.center).frame(maxWidth: 460)
                    Button("Try Again") { Task { await refresh() } }.cinlumProminent()
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(28)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { contentWidth = $0 }
        .task(id: selectedServerId) {
            guard appState.canManageServer(selectedServerId) else { return }
            snapshot = nil
            dashboardAvailable = false
            await refresh()
            // Auto-refresh live sessions every 6 seconds while on Now Playing
            while !Task.isCancelled {
                do { try await Task.sleep(nanoseconds: 6_000_000_000) } catch { break }
                if (selectedTab == .nowPlaying || !maintenanceRequestedAt.isEmpty) && editingUser == nil && !showCreateUserSheet && !actionInProgress {
                    await refresh(silent: true)
                }
            }
        }
        .sheet(item: $editingUser) { user in
            if let snap = snapshot, snap.canEditLibraryAccess {
                EditUserAccessSheet(serverId: snap.serverId, user: user, sections: snap.shareableSections) { msg in
                    statusBanner = .success(msg)
                    Task { await refresh() }
                }
            }
        }
        .sheet(item: $pinUser) { user in
            if let snap = snapshot {
                ManageProfilePinSheet(serverId: snap.serverId, user: user) {
                    statusBanner = .success("Plex PIN updated.")
                    appState.refreshLocalState()
                    Task { await refresh() }
                }
            }
        }
        .sheet(isPresented: $showCreateUserSheet) {
            if let snap = snapshot, snap.shareableSectionsLoaded {
                CreateManagedUserSheet(serverId: snap.serverId, sections: snap.shareableSections) { notice in
                    statusBanner = notice
                    Task { await refresh() }
                }
            } else {
                VStack(spacing: 16) {
                    Text("Could not load shareable libraries. Retry before creating a profile.")
                    Button("Retry") { Task { await refresh() } }.disabled(isLoading)
                    Button("Cancel") { showCreateUserSheet = false }
                }.padding()
            }
        }
        .alert("Empty Library Trash?", isPresented: Binding(
            get: { emptyTrashTarget != nil },
            set: { if !$0 { emptyTrashTarget = nil } }
        )) {
            Button("Cancel", role: .cancel) { emptyTrashTarget = nil }
            Button("Empty Trash", role: .destructive) {
                if let library = emptyTrashTarget, let snap = snapshot {
                    Task { await runAction(success: "Trash emptied for \(library.title).") {
                        try await appState.engine.adminEmptyTrash(serverId: snap.serverId, libraryId: library.id)
                    } }
                }
                emptyTrashTarget = nil
            }
        } message: { Text("Remove unavailable items from this library? Their metadata will be deleted from Plex.") }
        .alert("Stop Active Stream?", isPresented: Binding(
            get: { terminateTarget != nil },
            set: { if !$0 { terminateTarget = nil } }
        )) {
            TextField("Reason shown to viewer", text: $terminateReason)
            Button("Cancel", role: .cancel) { terminateTarget = nil }
            Button("Stop Stream", role: .destructive) {
                if let target = terminateTarget, let snap = snapshot {
                    Task { await runAction(success: "Stopped stream for \(target.userName).") {
                            try await appState.engine.adminTerminateSession(
                                serverId: snap.serverId,
                                sessionId: target.sessionId,
                                reason: terminateReason
                            )
                    }
                    }
                }
                terminateTarget = nil
            }
        } message: {
            if let target = terminateTarget {
                Text("Disconnect \(target.userName) watching \"\(target.title)\" on \(target.playerName)?")
            }
        }
        .alert("Delete Managed Profile?", isPresented: Binding(
            get: { deleteUserTarget != nil },
            set: { if !$0 { deleteUserTarget = nil } }
        )) {
            Button("Cancel", role: .cancel) { deleteUserTarget = nil }
            Button("Delete", role: .destructive) {
                if let user = deleteUserTarget, let snap = snapshot {
                    Task { await runAction(success: "Deleted managed profile \(user.name).") {
                        try await appState.engine.adminDeleteManagedUser(serverId: snap.serverId, userId: user.userId)
                    }
                    }
                }
                deleteUserTarget = nil
            }
        } message: {
            if let user = deleteUserTarget {
                Text("Remove managed Plex Home profile \"\(user.name)\"? This cannot be undone.")
            }
        }
    }

    // MARK: - Header

    private var headerBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Server Controls").cinlumText(.page)
                    if let snap = snapshot {
                        Text("\(snap.serverName) • \(snap.activeSessions.count) active stream\(snap.activeSessions.count == 1 ? "" : "s") • \(snap.users.count) profile\(snap.users.count == 1 ? "" : "s")")
                            .font(.system(size: CinlumLayout.tv(11.5, 24)))
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 0)
                Button {
                    Task { await refresh() }
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 15, weight: .semibold))
                        .frame(width: 44, height: 44)
                        .background(surfaceColor, in: Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Refresh Dashboard")
                .help("Refresh Dashboard")
                .disabled(isLoading || actionInProgress)
            }

            #if os(iOS)
            if typeSize.isAccessibilitySize {
                Picker("Server section", selection: $selectedTab) {
                    ForEach(AdminTab.allCases) { tab in Text(tabLabel(tab)).tag(tab) }
                }
                .pickerStyle(.menu)
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) { sectionButtons }.fixedSize(horizontal: true, vertical: false)
                    LazyVGrid(columns: Array(repeating: GridItem(.flexible()), count: 2), spacing: 4) {
                        sectionButtons
                    }
                }
            }
            #else
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) { sectionButtons }
            }
            #endif
        }
        .padding(.horizontal, CinlumLayout.inset)
        .padding(.vertical, 10)
    }

    private var sectionButtons: some View {
        ForEach(AdminTab.allCases) { tab in
            let isSelected = selectedTab == tab
            Button { selectedTab = tab } label: {
                Text(tabLabel(tab))
                    .font(.system(size: CinlumLayout.tv(12.5, 26), weight: isSelected ? .semibold : .medium))
                    .foregroundStyle(Color.primary)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    #if os(iOS)
                    .frame(maxWidth: .infinity, minHeight: 40)
                    #endif
                    .background(surfaceColor, in: Capsule())
                    .overlay(Capsule().strokeBorder(isSelected ? accentColor : .secondary.opacity(0.18), lineWidth: isSelected ? 2 : 1))
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(isSelected ? .isSelected : [])
        }
    }

    private func tabLabel(_ tab: AdminTab) -> String {
        guard let snap = snapshot else { return tab.rawValue }
        switch tab {
        case .nowPlaying: return "Now Playing (\(snap.activeSessions.count))"
        case .users: return "Profiles (\(snap.users.count))"
        case .libraries: return "Libraries (\(snap.libraries.count))"
        case .history: return "History"
        }
    }

    // MARK: - Tab 1: Now Playing

    private func nowPlayingTab(_ snap: AdminDashboardSnapshot) -> some View {
        let totalBwMbps = Double(snap.activeSessions.reduce(0) { $0 + $1.bandwidthKbps }) / 1000.0
        let transcodeCount = snap.activeSessions.filter(\.isTranscoding).count
        let directCount = snap.activeSessions.count - transcodeCount

        return VStack(alignment: .leading, spacing: 20) {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: typeSize.isAccessibilitySize ? 290 : 206), spacing: 12)], spacing: 12) {
                statTile(title: "Active Streams", value: "\(snap.activeSessions.count)", icon: "play.tv.fill", color: accentColor)
                statTile(title: "Direct Play", value: "\(directCount)", icon: "bolt.fill", color: .green)
                statTile(title: "Transcoding", value: "\(transcodeCount)", icon: "cpu.fill", color: transcodeCount > 0 ? .orange : .secondary)
                statTile(title: "Bandwidth", value: String(format: "%.1f Mbps", totalBwMbps), icon: "network", color: .blue)
            }

            if snap.activeSessions.isEmpty {
                VStack(spacing: 12) {
                    Image(systemName: "tv.slash")
                        .font(.system(size: 38))
                        .foregroundStyle(.secondary)
                    Text("Nobody Is Watching Right Now")
                        .font(.headline)
                    Text("Live streams, playback quality, and viewer controls appear here automatically.")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
                .padding(44)
                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 16))
                .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(.white.opacity(0.07)))
            } else {
                VStack(spacing: 12) {
                    ForEach(snap.activeSessions, id: \.sessionId) { s in
                        activeSessionCard(s)
                    }
                }
            }

            if !snap.activities.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text("BACKGROUND SERVER ACTIVITIES")
                        .font(.system(size: 11, weight: .bold))
                        .foregroundStyle(.secondary)
                    VStack(spacing: 8) {
                        ForEach(snap.activities, id: \.uuid) { act in
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    Text(act.title).fontWeight(.semibold)
                                    Spacer()
                                    Text("\(Int(act.progress.isFinite ? max(0, min(100, act.progress)) : 0))%").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                }
                                if !act.subtitle.isEmpty {
                                    Text(act.subtitle).font(.caption).foregroundStyle(.secondary)
                                }
                                ProgressView(value: act.progress.isFinite ? max(0, min(100, act.progress)) : 0, total: 100)
                                    .tint(accentColor)
                            }
                            .padding(14)
                            .background(surfaceColor, in: RoundedRectangle(cornerRadius: 12))
                        }
                    }
                }
            }
        }
    }

    private func statTile(title: String, value: String, icon: String, color: Color) -> some View {
        HStack(spacing: 12) {
            Image(systemName: icon)
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(color)
                .frame(width: 38, height: 38)
                .background(color.opacity(0.16), in: RoundedRectangle(cornerRadius: 10))
            VStack(alignment: .leading, spacing: 2) {
                Text(value).font(.system(size: CinlumLayout.tv(20, 38), weight: .bold, design: .rounded))
                Text(title).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
        }
        .padding(14)
        .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
    }

    private func activeSessionCard(_ s: AdminActiveSession) -> some View {
        let progress = s.durationMs > 0 ? min(1.0, max(0.0, Double(s.viewOffsetMs) / Double(s.durationMs))) : 0.0
        return HStack(alignment: .top, spacing: 12) {
            Group {
                if let thumb = s.thumbUrl, let url = URL(string: thumb) {
                    AsyncImage(url: url) { img in
                        img.resizable().aspectRatio(contentMode: .fill)
                    } placeholder: {
                        Color.white.opacity(0.06)
                    }
                } else {
                    Color.white.opacity(0.06)
                        .overlay(Image(systemName: "film").foregroundStyle(.secondary))
                }
            }
            .frame(width: narrow ? 48 : 68, height: narrow ? 72 : 102)
            .clipShape(RoundedRectangle(cornerRadius: 8))

            VStack(alignment: .leading, spacing: 6) {
                row(8) {
                    Text(s.userName)
                        .font(.system(size: 13.5, weight: .bold))
                        .foregroundStyle(accentColor)
                    BadgePill(
                        text: s.playerState.uppercased(),
                        tint: s.playerState == "playing" ? .green.opacity(0.85) : .orange.opacity(0.85)
                    )
                    BadgePill(
                        text: s.isTranscoding ? "TRANSCODE" : "DIRECT PLAY",
                        tint: s.isTranscoding ? .orange.opacity(0.85) : .indigo.opacity(0.85)
                    )
                    if s.bandwidthKbps > 0 {
                        BadgePill(
                            text: String(format: "%.1f Mbps • %@", Double(s.bandwidthKbps) / 1000.0, s.location.uppercased()),
                            tint: .white.opacity(0.14)
                        )
                    }
                    if !narrow { Spacer() }
                    if !s.sessionId.isEmpty {
                        Button(role: .destructive) {
                            terminateTarget = s
                        } label: {
                            Label("Stop Stream", systemImage: "stop.circle.fill")
                                .font(.caption.bold())
                                .foregroundStyle(.red)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 5)
                                .background(.red.opacity(0.14), in: Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                }

                Text(s.title)
                    .font(.system(size: 16, weight: .bold))
                if let library = s.libraryTitle {
                    Label(library, systemImage: "books.vertical").font(.caption).foregroundStyle(.secondary)
                }
                if let sub = s.subtitle {
                    Text(sub).font(.subheadline).foregroundStyle(.secondary)
                }

                row(6) {
                    Label("\(s.playerName) \(s.playerPlatform.isEmpty ? "" : "(\(s.playerPlatform))")", systemImage: "display")
                    Text("• Video: \(s.videoDecision) • Audio: \(s.audioDecision)")
                }
                .font(.caption)
                .foregroundStyle(.secondary)

                row(6) {
                    ProgressView(value: progress).tint(accentColor)
                    Text("\(formatDurationMs(s.viewOffsetMs)) / \(formatDurationMs(s.durationMs))")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .background(surfaceColor, in: RoundedRectangle(cornerRadius: 16))
        .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(.white.opacity(0.08)))
    }

    // MARK: - Tab 2: Managed Profiles & Library Access

    private func usersTab(_ snap: AdminDashboardSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            row() {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Managed Profiles & Shared Users")
                        .font(.headline)
                    Text("Control which libraries, downloads, Live TV, and content restrictions each profile can access.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if !narrow { Spacer() }
                Button {
                    showCreateUserSheet = true
                } label: {
                    Label("Add Managed Profile", systemImage: "person.badge.plus")
                        .font(.system(size: 12.5, weight: .semibold))
                }
                .cinlumProminent()
                .tint(accentColor)
            }

            if !snap.canEditLibraryAccess {
                Text("Library access could not be loaded. Retry before editing access.")
                Button("Retry") { Task { await refresh() } }.disabled(isLoading)
            }
            VStack(spacing: 10) {
                ForEach(snap.users, id: \.userId) { user in
                    let sharedCount = user.sections.filter(\.isShared).count
                    let totalCount = snap.shareableSections.isEmpty ? user.sections.count : snap.shareableSections.count
                    row() {
                        HStack(alignment: .top, spacing: 10) {
                            ProfileAvatar(identity: user.uuid.isEmpty ? user.userId : user.uuid, url: user.thumbUrl)

                            VStack(alignment: .leading, spacing: 4) {
                                Text(user.name).font(.system(size: 15, weight: .bold))
                                HStack(spacing: 6) {
                                    if user.isAdmin { BadgePill(text: "ADMIN", tint: .orange) }
                                    else if user.isManaged { BadgePill(text: "MANAGED", tint: .indigo) }
                                    else { BadgePill(text: "FRIEND", tint: .teal) }
                                    if user.isPinProtected {
                                        Image(systemName: "lock.fill").font(.caption2).foregroundStyle(.secondary)
                                    }
                                }

                                row(4) {
                                    if user.isAdmin {
                                        Text("Full Owner Access • All Libraries")
                                    } else if !snap.canEditLibraryAccess {
                                        Text("Library access unavailable")
                                    } else if totalCount > 0 {
                                        Text("\(sharedCount) / \(totalCount) Libraries Shared")
                                        if user.allowSync { Text("• Downloads") }
                                        if user.allowTuners { Text("• Live TV") }
                                        if !user.filterMovies.isEmpty { Text("• Restricted") }
                                    } else {
                                        Text("No library share configured")
                                    }
                                }
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            }
                        }

                        if !narrow { Spacer() }

                        if user.isManaged || user.isAdmin {
                            Button { pinUser = user } label: {
                                Label(user.isPinProtected ? "Manage PIN" : "Set PIN", systemImage: "lock")
                            }.buttonStyle(.bordered)
                        }
                        if !user.isAdmin {
                            if user.sharedServerId != nil || user.isManaged {
                                Button {
                                    editingUser = user
                                } label: {
                                    Label("Manage Libraries", systemImage: "slider.horizontal.3")
                                        .font(.system(size: 12.5, weight: .semibold))
                                        .padding(.horizontal, 12)
                                        .padding(.vertical, 7)
                                        .background(.white.opacity(0.08), in: Capsule())
                                }
                                .buttonStyle(.plain)
                                .disabled(!snap.canEditLibraryAccess)
                            }

                            if user.isManaged {
                                Button(role: .destructive) {
                                    deleteUserTarget = user
                                } label: {
                                    Image(systemName: "trash")
                                        .foregroundStyle(.red.opacity(0.85))
                                        .padding(8)
                                        .background(.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                                }
                                .buttonStyle(.plain)
                                .help("Remove Managed Profile")
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(14)
                    .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
                }
            }
        }
    }

    // MARK: - Tab 3: Libraries & Maintenance

    private func librariesTab(_ snap: AdminDashboardSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 20) {
            row() {
                Text("Server Maintenance").font(.headline)
                if !narrow { Spacer() }
                Button("Optimize Database", systemImage: "cylinder.split.1x2") {
                    Task { await runAction(success: "Database optimization started.") {
                                try await appState.engine.adminRunMaintenance(serverId: snap.serverId, action: "optimize")
                                maintenanceRequestedAt["optimize"] = Date()
                            } }
                }
                .buttonStyle(.bordered)
                .disabled(maintenanceRunning("optimize", in: snap))
                Button("Clean Bundles", systemImage: "sparkles") {
                    Task { await runAction(success: "Bundle cleanup started.") {
                                try await appState.engine.adminRunMaintenance(serverId: snap.serverId, action: "clean_bundles")
                                maintenanceRequestedAt["clean_bundles"] = Date()
                            } }
                }
                .buttonStyle(.bordered)
                .disabled(maintenanceRunning("clean_bundles", in: snap))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(16)
            .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
            .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))

            VStack(spacing: 10) {
                ForEach(snap.libraries) { lib in
                    row() {
                        Image(systemName: lib.kind == .shows ? "tv" : (lib.kind == .music ? "music.note" : "film"))
                            .font(.title3)
                            .foregroundStyle(accentColor)
                            .frame(width: 34, height: 34)
                            .background(accentColor.opacity(0.14), in: RoundedRectangle(cornerRadius: 8))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(lib.title).fontWeight(.semibold)
                            Text("Section #\(lib.id) • \(String(describing: lib.kind).capitalized)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        if !narrow { Spacer() }
                        Button("Scan Files") {
                            Task { await runAction(success: "Scanning \(lib.title)...") {
                                try await appState.engine.adminScanLibrary(serverId: snap.serverId, libraryId: lib.id, forceMetadata: false)
                            } }
                        }
                        .buttonStyle(.bordered)

                        Button("Refresh Metadata") {
                            Task { await runAction(success: "Refreshing metadata for \(lib.title)...") {
                                try await appState.engine.adminScanLibrary(serverId: snap.serverId, libraryId: lib.id, forceMetadata: true)
                            } }
                        }
                        .buttonStyle(.bordered)

                        Button("Empty Trash") { emptyTrashTarget = lib }
                        .buttonStyle(.bordered)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(14)
                    .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
                }
            }
        }
    }

    // MARK: - Tab 4: Watch History

    private func historyTab(_ snap: AdminDashboardSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            if snap.historyLoaded {
                Text(snap.recentPlaysHeading)
                    .font(.headline)
            } else {
                Text("Watch history is unavailable.").font(.headline)
                Button("Retry") { Task { await refresh() } }.disabled(isLoading)
            }

            VStack(spacing: 8) {
                ForEach(snap.recentHistory, id: \.historyId) { entry in
                    HStack(spacing: 14) {
                        Group {
                            if let thumb = entry.thumbUrl, let url = URL(string: thumb) {
                                AsyncImage(url: url) { img in
                                    img.resizable().aspectRatio(contentMode: .fill)
                                } placeholder: {
                                    Color.white.opacity(0.06)
                                }
                            } else {
                                Color.white.opacity(0.06)
                            }
                        }
                        .frame(width: 40, height: 60)
                        .clipShape(RoundedRectangle(cornerRadius: 6))

                        row(8) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(entry.title).fontWeight(.semibold)
                                Text(entry.userName).font(.subheadline.weight(.medium))
                                Text([entry.subtitle, entry.mediaType.capitalized].compactMap { $0 }.joined(separator: " • "))
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            if !narrow { Spacer() }
                            if entry.viewedAtEpoch > 0 {
                                Text(Date(timeIntervalSince1970: TimeInterval(entry.viewedAtEpoch)), style: .relative)
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(12)
                    .background(surfaceColor, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.white.opacity(0.06)))
                }
            }
        }
    }

    private func maintenanceRunning(_ action: String, in snapshot: AdminDashboardSnapshot) -> Bool {
        maintenanceRequestedAt[action] != nil || snapshot.hasMaintenanceActivity(action)
    }

    @MainActor
    private func runAction(success: String, operation: () async throws -> Void) async {
        guard appState.canManageServer(selectedServerId), !actionInProgress else { return }
        actionInProgress = true
        errorMessage = nil
        statusBanner = nil
        do {
            try await operation()
            statusBanner = .success(success)
            actionInProgress = false
            await refresh()
        } catch {
            actionInProgress = false
            errorMessage = error.userFacingMessage
        }
    }

    @MainActor
    private func refresh(silent: Bool = false) async {
        guard appState.canManageServer(selectedServerId), !actionInProgress, !silent || !isLoading else { return }
        let request = UUID()
        refreshID = request
        let serverId = selectedServerId
        isLoading = true
        defer { if refreshID == request { isLoading = false } }
        do {
            let result = try await appState.engine.adminGetDashboard(serverId: serverId)
            guard request == refreshID, serverId == selectedServerId, !Task.isCancelled, appState.canManageServer(serverId) else { return }
            snapshot = result
            maintenanceRequestedAt = result.pendingMaintenance(maintenanceRequestedAt)
            if !silent || !dashboardAvailable { errorMessage = nil }
            dashboardAvailable = true
        } catch {
            guard request == refreshID, serverId == selectedServerId, !Task.isCancelled, appState.canManageServer(serverId) else { return }
            dashboardAvailable = false
            errorMessage = error.userFacingMessage
        }
    }

}

// MARK: - Manage Library Access & Permissions Sheet

extension AdminManagedUser: Identifiable {
    public var id: String { userId }
}

private struct EditUserAccessSheet: View {
    let serverId: String
    let user: AdminManagedUser
    let sections: [AdminSectionAccess]
    let onSaved: (String) -> Void

    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    @State private var enabledSectionIds: Set<Int64>
    @State private var allowSync: Bool
    @State private var allowChannels: Bool
    @State private var allowTuners: Bool
    @State private var allowCameraUpload: Bool
    @State private var allowSubtitleAdmin: Bool
    @State private var filterMovies: String
    @State private var filterTelevision: String
    @State private var filterMusic: String
    @State private var isSaving = false
    @State private var errorMsg: String?

    init(serverId: String, user: AdminManagedUser, sections: [AdminSectionAccess], onSaved: @escaping (String) -> Void) {
        self.serverId = serverId
        self.user = user
        self.sections = sections.isEmpty ? user.sections : sections
        self.onSaved = onSaved
        _enabledSectionIds = State(initialValue: Set(user.sections.filter(\.isShared).map(\.sectionId)))
        _allowSync = State(initialValue: user.allowSync)
        _allowChannels = State(initialValue: user.allowChannels)
        _allowTuners = State(initialValue: user.allowTuners)
        _allowCameraUpload = State(initialValue: user.allowCameraUpload)
        _allowSubtitleAdmin = State(initialValue: user.allowSubtitleAdmin)
        _filterMovies = State(initialValue: user.filterMovies)
        _filterTelevision = State(initialValue: user.filterTelevision)
        _filterMusic = State(initialValue: user.filterMusic)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Manage Access: \(user.name)").font(.title3.bold())
                    Text("\(enabledSectionIds.count) of \(sections.count) libraries enabled")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("All") { enabledSectionIds = Set(sections.map(\.sectionId)) }.buttonStyle(.bordered)
                Button("None") { enabledSectionIds = [] }.buttonStyle(.bordered)
            }

            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("LIBRARIES").font(.caption.bold()).foregroundStyle(.secondary)
                        ForEach(sections, id: \.sectionId) { sec in
                            Toggle(isOn: Binding(
                                get: { enabledSectionIds.contains(sec.sectionId) },
                                set: { on in
                                    if on { enabledSectionIds.insert(sec.sectionId) }
                                    else { enabledSectionIds.remove(sec.sectionId) }
                                }
                            )) {
                                HStack {
                                    Text(sec.title).fontWeight(.medium)
                                    Spacer()
                                    Text(sec.kind.capitalized).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            .padding(.vertical, 3)
                        }
                    }

                    Divider()

                    if user.sharedServerId == nil {
                        Text("Create the library share first. You can then edit permissions and restrictions here.")
                    } else {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("PERMISSIONS").font(.caption.bold()).foregroundStyle(.secondary)
                            Toggle("Allow Downloads / Sync", isOn: $allowSync)
                            Toggle("Allow Live TV & DVR Tuners", isOn: $allowTuners)
                            Toggle("Allow Channels", isOn: $allowChannels)
                            Toggle("Allow Subtitle Management", isOn: $allowSubtitleAdmin)
                            Toggle("Allow Camera Upload", isOn: $allowCameraUpload)
                        }

                        Divider()

                        VStack(alignment: .leading, spacing: 8) {
                            Text("CONTENT RESTRICTIONS (OPTIONAL)").font(.caption.bold()).foregroundStyle(.secondary)
                            TextField("Movie Filter (e.g. contentRating=G,PG,PG-13)", text: $filterMovies).cinlumFieldStyle()
                            TextField("TV Filter (e.g. contentRating=TV-G,TV-PG)", text: $filterTelevision).cinlumFieldStyle()
                            TextField("Music Filter", text: $filterMusic).cinlumFieldStyle()
                        }
                    }
                }
                .padding(.trailing, 8)
            }
            .frame(maxHeight: 380)

            if let err = errorMsg {
                Text(err).font(.caption).foregroundStyle(.red)
            }

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button(isSaving ? "Saving..." : "Save Changes") {
                    save()
                }
                .cinlumProminent()
                .tint(CinlumTheme.accent(from: appState.settings.accentHex))
                .disabled(isSaving)
            }
        }
        .padding(22)
        #if os(macOS)
        .frame(width: 500)
        #else
        .frame(maxWidth: 500)
        #endif
    }

    private func save() {
        guard !isSaving else { return }
        guard user.sharedServerId != nil || !enabledSectionIds.isEmpty else {
            errorMsg = "Select at least one library to create the share."
            return
        }
        isSaving = true
        errorMsg = nil
        Task {
            do {
                if let ssId = user.sharedServerId {
                    let update = AdminUserAccessUpdate(
                        sharedServerId: ssId,
                        librarySectionIds: Array(enabledSectionIds).sorted(),
                        allowSync: allowSync,
                        allowChannels: allowChannels,
                        allowTuners: allowTuners,
                        allowCameraUpload: allowCameraUpload,
                        allowSubtitleAdmin: allowSubtitleAdmin,
                        filterMovies: filterMovies,
                        filterTelevision: filterTelevision,
                        filterMusic: filterMusic
                    )
                    try await appState.engine.adminUpdateUserAccess(serverId: serverId, update: update)
                } else {
                    try await appState.engine.adminCreateUserShare(serverId: serverId, userId: user.userId,
                        librarySectionIds: enabledSectionIds.sorted())
                }
                onSaved("Updated library access for \(user.name).")
                dismiss()
            } catch {
                errorMsg = error.userFacingMessage
            }
            isSaving = false
        }
    }
}

// MARK: - Create Managed Profile Sheet

private struct CreateManagedUserSheet: View {
    let serverId: String
    let sections: [AdminSectionAccess]
    let onFinished: (AdminNotice) -> Void

    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    @State private var name = ""
    @State private var pin = ""
    @State private var selectedSectionIds: Set<Int64>
    @State private var isSaving = false
    @State private var errorMsg: String?

    init(serverId: String, sections: [AdminSectionAccess], onFinished: @escaping (AdminNotice) -> Void) {
        self.serverId = serverId
        self.sections = sections
        self.onFinished = onFinished
        _selectedSectionIds = State(initialValue: Set(sections.map(\.sectionId)))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Create Managed Plex Home Profile").font(.title3.bold())
            TextField("Profile Name (e.g. Kids, Guest)", text: $name).cinlumFieldStyle()
            SecureField("Plex PIN (4 digits, optional)", text: $pin).cinlumFieldStyle()

            if sections.isEmpty {
                Text("This server has no shareable Plex libraries.")
            } else {
                Text("INITIAL LIBRARY ACCESS").font(.caption.bold()).foregroundStyle(.secondary)
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(sections, id: \.sectionId) { sec in
                            Toggle(sec.title, isOn: Binding(
                                get: { selectedSectionIds.contains(sec.sectionId) },
                                set: { on in
                                    if on { selectedSectionIds.insert(sec.sectionId) }
                                    else { selectedSectionIds.remove(sec.sectionId) }
                                }
                            ))
                        }
                    }
                }
                .frame(maxHeight: 220)
            }

            if let err = errorMsg {
                Text(err).font(.caption).foregroundStyle(.red)
            }

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button(isSaving ? "Creating..." : "Create Profile") {
                    create()
                }
                .cinlumProminent()
                .tint(CinlumTheme.accent(from: appState.settings.accentHex))
                .disabled(isSaving || selectedSectionIds.isEmpty || name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .padding(22)
        #if os(macOS)
        .frame(width: 440)
        #else
        .frame(maxWidth: 440)
        #endif
    }

    private func create() {
        guard !isSaving, !selectedSectionIds.isEmpty else { return }
        isSaving = true
        errorMsg = nil
        Task {
            defer { isSaving = false }
            do {
                try await appState.engine.adminCreateManagedUserWithPin(
                    serverId: serverId,
                    name: name.trimmingCharacters(in: .whitespaces),
                    librarySectionIds: Array(selectedSectionIds).sorted(), pin: pin.isEmpty ? nil : pin
                )
                onFinished(.success("Created managed profile \"\(name)\"."))
            } catch {
                guard let warning = AdminNotice(creationError: error) else {
                    errorMsg = error.userFacingMessage
                    return
                }
                onFinished(warning)
            }
            dismiss()
        }
    }
}

private struct ManageProfilePinSheet: View {
    let serverId: String
    let user: AdminManagedUser
    let onSaved: () -> Void
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss
    @State private var pin = ""
    @State private var currentPin = ""
    @State private var isSaving = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Plex PIN · \(user.name)").font(.title3.bold())
            Text("Changes apply to this Plex Home profile on every device.").font(.subheadline).foregroundStyle(.secondary)
            if user.isAdmin && user.isPinProtected { SecureField("Current Plex PIN", text: $currentPin).cinlumFieldStyle() }
            SecureField("New Plex PIN (4 digits)", text: $pin).cinlumFieldStyle()
            if let error { Text(error).font(.caption).foregroundStyle(.red) }
            HStack {
                Button("Cancel") { dismiss() }
                Spacer()
                if user.isPinProtected { Button("Remove PIN") { save(remove: true) } }
                Button(isSaving ? "Saving…" : "Save PIN") { save(remove: false) }.cinlumProminent()
            }.disabled(isSaving)
        }.padding(22).frame(maxWidth: 460)
    }

    private func save(remove: Bool) {
        isSaving = true
        error = nil
        Task {
            do {
                try await appState.engine.adminSetProfilePin(serverId: serverId, profileUuid: user.uuid,
                    newPin: remove ? nil : pin, currentPin: currentPin.isEmpty ? nil : currentPin)
                pin = ""; currentPin = ""
                onSaved(); dismiss()
            } catch { self.error = error.userFacingMessage; pin = ""; currentPin = "" }
            isSaving = false
        }
    }
}
