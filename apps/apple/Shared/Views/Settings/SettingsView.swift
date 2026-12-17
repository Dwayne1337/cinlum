import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var appState: AppState
    @State private var selectedSection: SettingsSection = .appearance
    @State private var exportStatus: String?
    @State private var exportedJSON: String?
    @State private var importJSON = ""
    @State private var showSidebarEditor = false
    @State private var showHomeEditor = false

    init(initialSection: SettingsSection = .appearance) {
        _selectedSection = State(initialValue: initialSection)
    }

    enum SettingsSection: String, CaseIterable, Identifiable {
        case appearance = "Appearance"
        case servers = "Servers"
        case sidebar = "Sidebar"
        case home = "Home Screen"
        case playback = "Playback"
        case audioSubtitles = "Audio & Subtitles"
        case services = "Services"
        case shortcuts = "Shortcuts"
        case data = "Data & Backup"

        var id: String { rawValue }

        var icon: String {
            switch self {
            case .appearance: return "paintbrush.fill"
            case .sidebar: return "sidebar.left"
            case .home: return "house.fill"
            case .servers: return "server.rack"
            case .playback: return "play.tv.fill"
            case .audioSubtitles: return "waveform"
            case .services: return "puzzlepiece.extension.fill"
            case .shortcuts: return "keyboard.fill"
            case .data: return "externaldrive.fill"
            }
        }

        var iconColor: Color {
            switch self {
            case .appearance: return .orange
            case .sidebar: return .green
            case .home: return .cyan
            case .servers: return .blue
            case .playback: return .purple
            case .audioSubtitles: return .pink
            case .services: return .teal
            case .shortcuts: return .indigo
            case .data: return .gray
            }
        }

        var subtitle: String {
            switch self {
            case .appearance: return "Theme, accent color, regional formats, and layout preferences"
            case .sidebar: return "Visible shortcuts, libraries, and library order"
            case .home: return "Featured banner, visible sections, and section order"
            case .servers: return "Manage connected Plex, Jellyfin, and Emby servers"
            #if os(iOS)
            case .playback: return "Streaming quality, autoplay, and intro and credit skipping"
            #else
            case .playback: return "Video quality, HDR, hardware decoding, shaders, and automation"
            #endif
            case .audioSubtitles: return "Passthrough, channel layout, loudness, and subtitle styling"
            case .services: return "Discord, Watch Together, Seerr, MDBList, and tracker sync"
            case .shortcuts: return "Player keyboard controls and hotkeys"
            case .data: return "Download directory and JSON settings backup"
            }
        }
    }

    private let accentSwatches: [(name: String, hex: String)] = [
        ("Plex Gold", "#E5A00D"),
        ("Ocean", "#3B82F6"),
        ("Indigo", "#6366F1"),
        ("Violet", "#8B5CF6"),
        ("Rose", "#F43F5E"),
        ("Emerald", "#10B981"),
        ("Coral", "#F97316"),
        ("Teal", "#14B8A6")
    ]

    private func fieldWidth(tv: CGFloat) -> CGFloat {
        #if os(iOS)
        return .infinity
        #else
        return CinlumLayout.tv(320, tv)
        #endif
    }

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var surfaceColor: Color {
        CinlumTheme.surface(for: appState.settings.themeMode)
    }

    var body: some View {
        Group {
            #if os(iOS)
            mobileSettings
            #elseif os(tvOS)
            navigationLayout
            #else
            desktopSplitLayout
            #endif
        }
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .onChange(of: appState.settings) { _, _ in
            appState.saveSettings()
        }
        // Swift String equality can hide a byte-level edit to a proxy path.
        .onChange(of: appState.seerrRevision) { _, _ in
            if appState.seerrNeedsSave { appState.saveSettings() }
        }
    }

    // MARK: - Desktop two-column layout

    private var desktopSplitLayout: some View {
        HStack(spacing: 0) {
            // Left modern settings rail
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Settings")
                        .font(.system(size: 20, weight: .bold, design: .rounded))
                        .padding(.horizontal, 12)
                        .padding(.top, 18)
                        .padding(.bottom, 10)

                    ForEach(SettingsSection.allCases) { section in
                        let isSelected = selectedSection == section
                        Button {
                            withAnimation(.easeInOut(duration: 0.16)) {
                                selectedSection = section
                            }
                        } label: {
                            HStack(spacing: 11) {
                                Image(systemName: section.icon)
                                    .font(.system(size: CinlumLayout.tv(12, 24), weight: .semibold))
                                    .foregroundStyle(.white)
                                    .frame(width: 26, height: 26)
                                    .background(section.iconColor.gradient, in: RoundedRectangle(cornerRadius: 7))

                                Text(section.rawValue)
                                    .font(.system(size: CinlumLayout.tv(13.5, 30), weight: isSelected ? .semibold : .medium))
                                    .foregroundStyle(Color.primary.opacity(isSelected ? 1 : 0.72))

                                Spacer()
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 7)
                            .background(
                                RoundedRectangle(cornerRadius: 10)
                                    .fill(isSelected ? accentColor.opacity(0.16) : .clear)
                            )
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 20)
            }
            .frame(width: 230)
            .background(surfaceColor.opacity(0.5))

            Divider().opacity(0.4)

            // Right detail pane
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(selectedSection.rawValue)
                            .font(.system(size: 26, weight: .bold, design: .rounded))
                        Text(selectedSection.subtitle)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }

                    sectionBody(for: selectedSection)
                }
                .frame(maxWidth: 700, alignment: .leading)
                .padding(32)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        #if os(macOS)
        .frame(minWidth: 740, minHeight: 540)
        #endif
    }

    #if os(iOS)
    private var mobileSettings: some View {
        List {
            Section {
                Button { appState.showProfileSwitcher = true } label: {
                    HStack {
                        Image(systemName: "person.crop.circle.fill").font(.largeTitle)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(appState.activeProfile?.name ?? "Default").font(.headline).foregroundStyle(.primary)
                            Text("Manage Cinlum profiles").font(.subheadline).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Image(systemName: "chevron.up.chevron.down").foregroundStyle(.secondary)
                    }.padding(.vertical, 4)
                }.buttonStyle(.plain)
                NavigationLink(value: SettingsSection.servers) {
                    HStack {
                        mobileLabel(.servers)
                        Spacer()
                        Text("\(appState.servers.count)").foregroundStyle(.secondary)
                    }
                }
            }
            Section("Player") {
                mobilePage(.playback)
                mobilePage(.audioSubtitles)
            }
            Section("Personalize") {
                mobilePage(.appearance)
            }
            Section("Layout") {
                mobilePage(.home)
                mobilePage(.sidebar)
            }
            Section {
                mobilePage(.services)
                mobilePage(.data)
            }
        }
        // Keep the forms out of the tab's initial view hierarchy.
        .navigationDestination(for: SettingsSection.self) { section in
            switch section {
            case .servers: MobileServersView()
            case .playback: mobilePlayback
            case .audioSubtitles: mobileAudio
            case .home, .sidebar: MobileLayoutSettings(home: section == .home)
            case .appearance, .services, .data, .shortcuts:
                ScrollView { sectionBody(for: section).padding(16) }
                    .background(CinlumTheme.background(for: appState.settings.themeMode))
                    .navigationTitle(section.rawValue).navigationBarTitleDisplayMode(.inline)
            }
        }
        .navigationTitle("Settings")
        .scrollContentBackground(.hidden)
        .background(CinlumTheme.background(for: appState.settings.themeMode))
    }

    private func mobileLabel(_ section: SettingsSection) -> some View {
        Label {
            Text(section.rawValue)
        } icon: {
            Image(systemName: section.icon).font(.system(size: 14, weight: .semibold))
                .foregroundStyle(.white).frame(width: 29, height: 29)
                .background(section.iconColor.gradient, in: RoundedRectangle(cornerRadius: 7))
        }.frame(minHeight: 36).contentShape(Rectangle())
    }

    private func mobilePage(_ section: SettingsSection) -> some View {
        NavigationLink(value: section) { mobileLabel(section) }
    }

    @AppStorage("automaticPiP") private var automaticPiP = true

    private var mobilePlayback: some View {
        Form {
            Section {
                videoSelectionPicker
            } footer: {
                Text("Applies to movies, episodes and clips. Press and hold a poster for more options.")
            }
            Section {
                Toggle("Automatic Picture in Picture", isOn: $automaticPiP)
            } footer: {
                Text("Keep watching when you leave Cinlum. Uses the system player and may require server conversion. Videos that require libmpv will pause.")
            }
            Section {
                Picker("Quality", selection: $appState.settings.transcodeQuality) {
                    Text("Original").tag(TranscodeQuality.original)
                    Text("1080p · 20 Mbps").tag(TranscodeQuality.p1080Mbps20)
                    Text("1080p · 12 Mbps").tag(TranscodeQuality.p1080Mbps12)
                    Text("1080p · 8 Mbps").tag(TranscodeQuality.p1080Mbps8)
                    Text("720p · 4 Mbps").tag(TranscodeQuality.p720Mbps4)
                    Text("720p · 2 Mbps").tag(TranscodeQuality.p720Mbps2)
                    Text("480p · 1.5 Mbps").tag(TranscodeQuality.p480Mbps15)
                    Text("360p · 720 kbps").tag(TranscodeQuality.p360Kbps720)
                    Text("240p · 320 kbps").tag(TranscodeQuality.p240Kbps320)
                }
                BufferAheadPicker(target: $appState.settings.cacheAhead)
                Toggle("Hardware decoding", isOn: $appState.settings.hardwareDecoding)
            } footer: {
                Text("Original uses the file on your server. Lower quality requires server conversion. Quality changes apply to the next stream. Buffer ahead updates during playback within memory limits.")
            }
            Section {
                Picker("Music quality", selection: $appState.settings.audioQuality) {
                    Text("Original").tag(AudioQualityPreset.original)
                    Text("320 kbps").tag(AudioQualityPreset.kbps320)
                    Text("192 kbps").tag(AudioQualityPreset.kbps192)
                    Text("128 kbps").tag(AudioQualityPreset.kbps128)
                }
            } footer: {
                Text("Jellyfin and Emby can convert music starting with the next track. Plex and offline files play at original quality.")
            }
            Section {
                Picker("Video fit", selection: $appState.settings.playbackDefaults.fit) {
                    Text("Fit").tag(VideoFit.fit)
                    Text("Fill").tag(VideoFit.fill)
                    Text("Stretch").tag(VideoFit.stretch)
                }
                Picker("Speed", selection: $appState.settings.playbackDefaults.speed) {
                    ForEach(appState.settings.playbackDefaults.speedOptions, id: \.self) { value in
                        Text(String(format: "%g×", value)).tag(value)
                    }
                }
                VStack {
                    HStack {
                        Text("Zoom")
                        Spacer()
                        Text("\(PlaybackDefaults.zoomPercent(appState.settings.playbackDefaults.zoom))%").monospacedDigit()
                        Button("Reset") { appState.settings.playbackDefaults.zoom = 1 }.buttonStyle(.borderless)
                    }
                    Slider(value: $appState.settings.playbackDefaults.zoom, in: 0.5...3, step: 0.05)
                        .accessibilityLabel("Default zoom")
                }
            } header: { Text("Video defaults") } footer: {
                Text("Pinch to zoom during playback. Double-tap either side to skip 10 seconds.")
            }
            Section {
                shaderPicker
            } footer: {
                Text("Applies to libmpv video. NVScaler requires SDR input. AVPlayer plays without shaders.")
            }
            Section("Episodes") {
                Toggle("Play next episode", isOn: $appState.settings.autoPlayNext)
                skipModePicker("Intros", kind: .intro)
                skipModePicker("Recaps", kind: .recap)
                skipModePicker("Credits", kind: .credits)
                autoSkipDelayPicker
            }
        }.navigationTitle("Playback").navigationBarTitleDisplayMode(.inline)
    }

    private var mobileAudio: some View {
        Form {
            Section {
                Toggle("Remember tracks per title", isOn: $appState.settings.rememberTracksPerTitle)
                Stepper("Audio delay  \(appState.settings.playbackDefaults.audioDelayMs) ms",
                        value: $appState.settings.playbackDefaults.audioDelayMs, in: -5000...5000, step: 50)
            } footer: { Text("Track choices and timing apply to original video playback.") }
            Section("Subtitles") {
                Stepper("Size  \(appState.settings.subtitleFontSize) pt", value: $appState.settings.subtitleFontSize,
                        in: 18...84, step: 2)
                Stepper("Position  \(appState.settings.playbackDefaults.subtitlePosition)%",
                        value: $appState.settings.playbackDefaults.subtitlePosition, in: 0...100, step: 5)
                Stepper("Delay  \(appState.settings.playbackDefaults.subtitleDelayMs) ms",
                        value: $appState.settings.playbackDefaults.subtitleDelayMs, in: -10000...10000, step: 100)
            }
        }.navigationTitle("Audio & Subtitles").navigationBarTitleDisplayMode(.inline)
    }
    #elseif os(tvOS)
    private var navigationLayout: some View {
        List {
            ForEach(SettingsSection.allCases.filter { $0 != .shortcuts }) { section in
                NavigationLink {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 20) {
                            sectionBody(for: section)
                        }
                        .padding(CinlumLayout.tv(20, 54))
                    }
                    .background(CinlumTheme.background(for: appState.settings.themeMode))
                    .cinlumPageTitle(section.rawValue)
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: section.icon)
                            .font(.system(size: CinlumLayout.tv(13, 26), weight: .semibold))
                            .foregroundStyle(.white)
                            .frame(width: CinlumLayout.tv(28, 56), height: CinlumLayout.tv(28, 56))
                            .background(section.iconColor.gradient, in: RoundedRectangle(cornerRadius: 7))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(section.rawValue).fontWeight(.medium)
                            Text(section.subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                    }
                    .padding(.vertical, 2)
                }
            }
        }
        #if !os(tvOS)
        .navigationTitle("Settings")
        #endif
    }
    #endif

    // MARK: - Section Bodies

    @ViewBuilder
    private func sectionBody(for section: SettingsSection) -> some View {
        switch section {
        case .appearance: appearanceSection
        case .sidebar:
            settingsCard(title: "Make It Yours") {
                VStack(alignment: .leading, spacing: 14) {
                    Text("Choose visible shortcuts and libraries, then arrange your library order.")
                        .font(.subheadline).foregroundStyle(.secondary)
                    Button("Customize \(SettingsSection.sidebar.rawValue)…", systemImage: "slider.horizontal.3") { showSidebarEditor = true }
                        .cinlumProminent().cinlumControlTint(accentColor)
                }.padding(18)
            }
            .sheet(isPresented: $showSidebarEditor) { SidebarCustomizationView() }
        case .home:
            settingsCard(title: "Your Home, Your Way") {
                VStack(alignment: .leading, spacing: 14) {
                    Text("Choose which sections appear on Home, arrange their order, and show or hide the featured banner.")
                        .font(.subheadline).foregroundStyle(.secondary)
                    Button("Customize Home Screen…", systemImage: "slider.horizontal.3") { showHomeEditor = true }
                        .cinlumProminent().cinlumControlTint(accentColor)
                }.padding(18)
            }
            .sheet(isPresented: $showHomeEditor) { HomeCustomizationView() }
        case .servers: serversSection
        case .playback: playbackSection
        case .audioSubtitles: audioSubtitlesSection
        case .services: servicesSection
        case .shortcuts: shortcutsSection
        case .data: dataSection
        }
    }

    private var appearanceSection: some View {
        VStack(alignment: .leading, spacing: 18) {
            settingsCard(title: "Theme") {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: CinlumLayout.tv(64, 180)), spacing: 8)]) {
                    themeCard(mode: .system, label: "System", previewBg: CinlumTheme.background(for: .system), previewBar: .primary.opacity(0.55))
                    themeCard(mode: .dark, label: "Dark", previewBg: Color(red: 0.08, green: 0.09, blue: 0.11), previewBar: .white.opacity(0.35))
                    themeCard(mode: .oled, label: "OLED", previewBg: .black, previewBar: .white.opacity(0.25))
                    themeCard(mode: .light, label: "Light", previewBg: Color(white: 0.92), previewBar: .black.opacity(0.25))
                }
                .padding(14)
            }

            settingsCard(title: "Accent Color") {
                VStack(alignment: .leading, spacing: 12) {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: CinlumLayout.tv(36, 74)), spacing: 4)]) {
                        ForEach(accentSwatches, id: \.hex) { swatch in
                            let selected = appState.settings.accentHex.caseInsensitiveCompare(swatch.hex) == .orderedSame
                            Button {
                                appState.settings.accentHex = swatch.hex
                            } label: {
                                Circle()
                                    .fill(Color(hex: swatch.hex) ?? .orange)
                                    .frame(width: CinlumLayout.tv(28, 56), height: CinlumLayout.tv(28, 56))
                                    .overlay(
                                        Circle()
                                            .strokeBorder(.white, lineWidth: selected ? 2.5 : 0)
                                            .padding(2)
                                    )
                                    .shadow(color: selected ? (Color(hex: swatch.hex) ?? .orange).opacity(0.6) : .clear, radius: 6)
                            }
                            .buttonStyle(.plain)
                            .help(swatch.name).accessibilityLabel(swatch.name)
                        }
                    }
                    Divider().opacity(0.35)
                    HStack {
                        Text("Custom Hex").font(.subheadline).foregroundStyle(.secondary)
                        Spacer()
                        TextField("#E5A00D", text: $appState.settings.accentHex)
                            .cinlumFieldStyle()
                            .font(.system(.body, design: .monospaced))
                            .frame(width: CinlumLayout.tv(110, 300))
                    }
                }
                .padding(14)
            }

            settingsCard(title: "Interface & Layout") {
                VStack(spacing: 0) {
                    settingsRow(title: "TV / Couch Mode Layout", subtitle: "Enlarge cards in scrolling media rows for viewing from a distance.") {
                        Toggle("TV / Couch Mode Layout", isOn: $appState.settings.forceTvMode).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Corner Spotlight Backdrop", subtitle: "Show ambient artwork behind Discover rows") {
                        Toggle("", isOn: $appState.settings.cornerSpotlightBackdrop).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Regional Formats", subtitle: "Date and number formats. Interface text is in English.") {
                        Picker("", selection: $appState.settings.languageCode) {
                            Text("English").tag("en")
                            Text("Deutsch").tag("de")
                            Text("Français").tag("fr")
                            Text("Español").tag("es")
                            Text("Nederlands").tag("nl")
                            Text("日本語").tag("ja")
                            Text("한국어").tag("ko")
                            Text("中文").tag("zh")
                        }
                        .labelsHidden()
                        .frame(width: CinlumLayout.tv(140, 350))
                    }
                }
            }
        }
    }

    private func themeCard(mode: ThemeMode, label: String, previewBg: Color, previewBar: Color) -> some View {
        let isSelected = appState.settings.themeMode == mode
        return Button {
            appState.settings.themeMode = mode
        } label: {
            VStack(spacing: 8) {
                ZStack(alignment: .topLeading) {
                    RoundedRectangle(cornerRadius: 9)
                        .fill(previewBg)
                        .frame(height: 54)
                    VStack(alignment: .leading, spacing: 5) {
                        RoundedRectangle(cornerRadius: 2).fill(accentColor).frame(width: 24, height: 5)
                        RoundedRectangle(cornerRadius: 2).fill(previewBar).frame(width: 44, height: 4)
                        RoundedRectangle(cornerRadius: 2).fill(previewBar.opacity(0.6)).frame(width: 32, height: 4)
                    }
                    .padding(10)
                }
                .overlay(
                    RoundedRectangle(cornerRadius: 9)
                        .strokeBorder(isSelected ? accentColor : .primary.opacity(0.18), lineWidth: isSelected ? 2 : 1)
                )

                Text(label)
                    .font(.system(size: CinlumLayout.tv(12, 24), weight: isSelected ? .semibold : .regular))
                    .foregroundStyle(Color.primary.opacity(isSelected ? 1 : 0.72))
            }
            .frame(maxWidth: .infinity)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private var serversSection: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("\(appState.servers.count) Connected Server\(appState.servers.count == 1 ? "" : "s")")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    appState.showAddServerSheet = true
                } label: {
                    Label("Add Server", systemImage: "plus")
                        .font(.system(size: CinlumLayout.tv(13, 26), weight: .semibold))
                }
                .cinlumProminent()
                .cinlumControlTint(accentColor)
            }

            ForEach(appState.plexAccounts, id: \.id) { account in
                HStack {
                    Label("Plex · \(account.accountName)", systemImage: "person.crop.circle")
                    Spacer()
                    Button("Plex profile · \(account.memberName)") {
                        appState.editingPlexAccount = account
                        appState.showAddServerSheet = true
                    }
                }
                .padding(CinlumLayout.tv(12, 24))
                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 16))
            }

            if appState.servers.isEmpty {
                VStack(spacing: 12) {
                    Image(systemName: "server.rack")
                        .font(.system(size: 36))
                        .foregroundStyle(.secondary)
                    Text("No Servers Connected")
                        .font(.headline)
                    Text("Connect a Plex, Jellyfin, or Emby server to start streaming.")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
                .padding(36)
                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
            } else {
                VStack(spacing: 10) {
                    ForEach(appState.servers) { srv in
                        VStack(alignment: .leading, spacing: 14) {
                            HStack(spacing: 14) {
                                ZStack {
                                    RoundedRectangle(cornerRadius: 10)
                                        .fill(serverTint(srv.serverType).opacity(0.18))
                                        .frame(width: 42, height: 42)
                                    Image(systemName: "server.rack")
                                        .font(.system(size: 17, weight: .semibold))
                                        .foregroundStyle(serverTint(srv.serverType))
                                }

                                VStack(alignment: .leading, spacing: 5) {
                                    Text(appState.sourceName(srv.id, fallback: srv.name))
                                        .font(.system(size: CinlumLayout.tv(15, 30), weight: .semibold))
                                    HStack(spacing: 8) {
                                        Circle()
                                            .fill(!appState.checkedServerIds.contains(srv.id) ? Color.secondary : (srv.isOnline ? .green : .orange))
                                            .frame(width: 7, height: 7)
                                        Text(appState.serverStatus(srv)).font(.caption).foregroundStyle(.secondary)
                                        BadgePill(text: String(describing: srv.serverType).uppercased(), tint: serverTint(srv.serverType).opacity(0.8))
                                    }
                                    Text(srv.baseUrl)
                                        .font(.system(size: CinlumLayout.tv(12, 24), design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }

                                Spacer(minLength: 0)
                            }
                            HStack(spacing: CinlumLayout.tv(12, 32)) {
                                if appState.canManageServer(srv.id) {
                                    NavigationLink {
                                        AdminDashboardView(selectedServerId: srv.id)
                                    } label: {
                                        Label("Controls", systemImage: "slider.horizontal.3")
                                    }
                                    .buttonStyle(.bordered)
                                }
                                Button(role: .destructive) {
                                    do {
                                        try appState.engine.removeServer(serverId: srv.id)
                                        appState.refreshLocalState()
                                        Task { await appState.refreshAll() }
                                    } catch {
                                        appState.errorBanner = error.userFacingMessage
                                    }
                                } label: {
                                    Label("Disconnect", systemImage: "trash")
                                }
                                .buttonStyle(.bordered)
                                .cinlumControlTint(.red)
                            }
                            .font(.system(size: CinlumLayout.tv(14, 26), weight: .semibold))
                        }
                        .padding(14)
                        .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                        .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.07)))
                    }
                }
            }
        }
    }

    private func serverTint(_ type: ServerType) -> Color {
        switch type {
        case .plex: return .orange
        case .jellyfin: return .purple
        case .emby: return .green
        }
    }

    private var videoSelectionPicker: some View {
        Picker("When selecting a video", selection: $appState.settings.playOnVideoSelect) {
            Text("Show details").tag(false)
            Text("Play or resume").tag(true)
        }
    }

    private var playbackSection: some View {
        VStack(alignment: .leading, spacing: 18) {
            settingsCard(title: "Playback") {
                settingsRow(title: "When selecting a video", subtitle: "Movies, episodes and clips") {
                    videoSelectionPicker.labelsHidden()
                }
            }
            settingsCard(title: "Streaming Quality") {
                VStack(spacing: 0) {
                    settingsRow(title: "Video Quality", subtitle: "Direct Play or transcode preset for the next stream") {
                        Picker("", selection: $appState.settings.transcodeQuality) {
                            Text("Original (Direct Play)").tag(TranscodeQuality.original)
                            Text("1080p • 20 Mbps").tag(TranscodeQuality.p1080Mbps20)
                            Text("1080p • 12 Mbps").tag(TranscodeQuality.p1080Mbps12)
                            Text("1080p • 8 Mbps").tag(TranscodeQuality.p1080Mbps8)
                            Text("720p • 4 Mbps").tag(TranscodeQuality.p720Mbps4)
                            Text("720p • 2 Mbps").tag(TranscodeQuality.p720Mbps2)
                            Text("480p • 1.5 Mbps").tag(TranscodeQuality.p480Mbps15)
                            Text("360p • 720 kbps").tag(TranscodeQuality.p360Kbps720)
                            Text("240p • 320 kbps").tag(TranscodeQuality.p240Kbps320)
                        }
                        .labelsHidden()
                        .frame(width: CinlumLayout.tv(200, 480))
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Buffer Ahead", subtitle: "Updates during playback. Memory limits may shorten the buffer.") {
                        BufferAheadPicker(target: $appState.settings.cacheAhead).labelsHidden()
                            .frame(width: CinlumLayout.tv(200, 480))
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Music Quality", subtitle: "Request a bitrate for the next track from Jellyfin or Emby. Plex and offline files play at original quality.") {
                        Picker("", selection: $appState.settings.audioQuality) {
                            Text("Original").tag(AudioQualityPreset.original)
                            Text("320 kbps").tag(AudioQualityPreset.kbps320)
                            Text("192 kbps").tag(AudioQualityPreset.kbps192)
                            Text("128 kbps").tag(AudioQualityPreset.kbps128)
                        }
                        .labelsHidden()
                        .frame(width: CinlumLayout.tv(150, 360))
                    }
                }
            }

            #if !os(iOS)
            settingsCard(title: "Video Engine & Display") {
                VStack(spacing: 0) {
                    settingsRow(title: "HDR", subtitle: "Apply dynamic HDR metadata on supported displays. Apple TV controls the output range.") {
                        Toggle("", isOn: $appState.settings.hdrEnabled).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Hardware Decoding", subtitle: decodingDescription) {
                        Toggle("", isOn: $appState.settings.hardwareDecoding).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Refresh-Rate Matching", subtitle: "Request the video frame rate when Match Frame Rate is enabled on Apple TV.") {
                        Toggle("", isOn: $appState.settings.refreshRateMatching).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Ambient Lighting Glow", subtitle: "Subtle edge glow around the video frame") {
                        Toggle("", isOn: $appState.settings.ambientLighting).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "GLSL Shader Preset", subtitle: shaderDescription) {
                        shaderPicker
                        .labelsHidden()
                        .frame(width: CinlumLayout.tv(160, 420))
                    }
                }
            }

            #endif
            settingsCard(title: "Automation") {
                VStack(spacing: 0) {
                    settingsRow(title: "Auto-Play Next Episode", subtitle: "Automatically queue the next episode when finished") {
                        Toggle("", isOn: $appState.settings.autoPlayNext).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Skip Intros", subtitle: "Choose whether to show a skip button or skip automatically") {
                        skipModePicker("Skip Intros", kind: .intro)
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Skip Recaps", subtitle: "Previously-on segments and recaps") {
                        skipModePicker("Skip Recaps", kind: .recap)
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Skip Credits", subtitle: "Choose whether to show a skip button or skip automatically") {
                        skipModePicker("Skip Credits", kind: .credits)
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Auto-Skip Delay", subtitle: "Keep the skip button visible before skipping automatically") {
                        autoSkipDelayPicker.labelsHidden().frame(width: CinlumLayout.tv(160, 420))
                    }
                }
            }
        }
    }

    private var autoSkipDelayPicker: some View {
        let delay = Binding<UInt16>(
            get: { appState.settings.autoSkipDelaySeconds ?? 5 },
            set: { appState.settings.autoSkipDelaySeconds = $0 }
        )
        let options = Set([0, 3, 5, 10, delay.wrappedValue]).sorted()
        return Picker("Auto-skip delay", selection: delay) {
            ForEach(options, id: \.self) { seconds in
                Text(seconds == 0 ? "Immediately" : seconds == 1 ? "1 second" : "\(seconds) seconds").tag(seconds)
            }
        }
    }

    private func skipModePicker(_ title: String, kind: MarkerKind) -> some View {
        Picker(title, selection: Binding<SkipMode>(
            get: { appState.settings.skipMode(for: kind) },
            set: { mode in
                switch kind {
                case .intro:
                    appState.settings.skipIntroMode = mode
                    appState.settings.autoSkipIntro = mode == .autoSkip
                case .recap: appState.settings.skipRecapMode = mode
                case .credits:
                    appState.settings.skipCreditsMode = mode
                    appState.settings.autoSkipCredits = mode == .autoSkip
                default: break
                }
            }
        )) {
            Text("Disabled").tag(SkipMode.disabled)
            Text("Show Skip Button").tag(SkipMode.showButton)
            Text("Auto Skip").tag(SkipMode.autoSkip)
        }
        #if !os(iOS)
        .labelsHidden().frame(width: CinlumLayout.tv(160, 420))
        #endif
    }

    private var audioSubtitlesSection: some View {
        VStack(alignment: .leading, spacing: 18) {
            settingsCard(title: "Audio Output") {
                VStack(spacing: 0) {
                    settingsRow(title: "Audio Passthrough", subtitle: "Pass bitstream audio directly to receiver") {
                        Toggle("", isOn: $appState.settings.audioPassthrough).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Channel Limit", subtitle: "Downmix multichannel audio when needed") {
                        Picker("", selection: $appState.settings.audioChannelLimit) {
                            Text("Auto").tag(AudioChannelLimit.auto)
                            Text("5.1 Surround").tag(AudioChannelLimit.surround51)
                            Text("Stereo 2.0").tag(AudioChannelLimit.stereo)
                        }
                        .labelsHidden()
                        .frame(width: CinlumLayout.tv(160, 420))
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Center-Channel Boost", subtitle: "Boost dialogue in supported 5.1 and 7.1 tracks during stereo downmix. Direct files only on Apple TV.") {
                        Toggle("", isOn: $appState.settings.centerChannelBoost).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Loudness Normalization", subtitle: normalizationDescription) {
                        Toggle("", isOn: $appState.settings.loudnessNormalization).labelsHidden()
                    }
                }
            }

            settingsCard(title: "Subtitles & Track Memory") {
                VStack(spacing: 0) {
                    settingsRow(title: "Subtitle Font Size", subtitle: subtitleSizeDescription) {
                        CinlumStepper(label: "", value: $appState.settings.subtitleFontSize, range: 18...84, step: 2)
                            .frame(width: CinlumLayout.tv(110, 300))
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Remember Tracks Per Title", subtitle: "Restore your chosen audio & subtitle tracks") {
                        Toggle("", isOn: $appState.settings.rememberTracksPerTitle).labelsHidden()
                    }
                }
            }
        }
    }

    private var shaderPicker: some View {
        Picker("Shader preset", selection: $appState.settings.shaderPreset) {
            Text("None").tag("none")
            Text("Anime4K Fast").tag("anime4k_fast")
            Text("Anime4K HQ").tag("anime4k_hq")
            Text("ArtCNN").tag("artcnn")
            Text("NVScaler").tag("nvscaler")
        }
    }

    private var normalizationDescription: String {
        #if os(tvOS)
        "Export only. Apple TV does not apply loudness normalization."
        #else
        "Level volume differences across titles"
        #endif
    }

    private var subtitleSizeDescription: String {
        #if os(tvOS)
        "\(appState.settings.subtitleFontSize) pt for export only. Apple TV does not apply this size."
        #else
        "\(appState.settings.subtitleFontSize) pt"
        #endif
    }

    private var decodingDescription: String {
        #if os(tvOS)
        "Apple TV manages decoding automatically. Save this preference for export."
        #else
        "Use Apple VideoToolbox acceleration."
        #endif
    }

    private var shaderDescription: String {
        #if os(tvOS)
        "Apple TV plays without shaders. This saves the preset for export to a device using libmpv."
        #else
        "Applies to supported libmpv video output. AVPlayer plays without shaders."
        #endif
    }

    private var discordDescription: String {
        #if os(tvOS)
        "Presence is unavailable on Apple TV. Save this preference for export to a supported desktop."
        #else
        "Show what you're watching on Discord."
        #endif
    }

    private var servicesSection: some View {
        VStack(alignment: .leading, spacing: 18) {
            settingsCard(title: "Watch Party & Remote") {
                VStack(spacing: 0) {
                    #if !os(iOS)
                    settingsRow(title: "Discord Rich Presence", subtitle: discordDescription) {
                        Toggle("", isOn: $appState.settings.discordRpcEnabled).labelsHidden()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    #endif
                    settingsRow(title: "Cinlum Companion Remote", subtitle: "Allow paired playback controls over unencrypted WebSocket on a trusted network. Port \(String(appState.settings.companionRemotePort)).") {
                        Toggle("Companion Remote", isOn: $appState.settings.companionRemoteEnabled).labelsHidden()
                    }
                    if let code = appState.pairingCode {
                        Text("Pairing code  \(code)").monospaced().privacySensitive().padding()
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Watch Together Relay", subtitle: "Custom or public Open Watch Party relay URL", stacked: true) {
                        TextField("wss://...", text: $appState.settings.watchTogetherRelayUrl)
                            .cinlumFieldStyle()
                            .frame(maxWidth: fieldWidth(tv: 600))
                    }
                }
            }

            settingsCard(title: "Requests & Ratings") {
                VStack(spacing: 0) {
                    settingsRow(title: "Seerr URL", subtitle: "Overseerr or Jellyseerr instance URL", stacked: true) {
                        TextField("https://seerr.example.com", text: $appState.settings.seerrAddress)
                            .cinlumFieldStyle()
                            .frame(maxWidth: fieldWidth(tv: 600))
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    if appState.settings.seerrHTTPAddress != nil {
                        settingsRow(title: "Allow HTTP for this Seerr URL",
                                    subtitle: "HTTP sends your API key and requests without encryption. Use only on a trusted network. Editing the URL clears permission.") {
                            Toggle("Allow unencrypted Seerr requests", isOn: $appState.settings.allowsSeerrHTTP).labelsHidden()
                        }
                        Divider().opacity(0.35).padding(.leading, 14)
                    }
                    settingsRow(title: "Seerr API Key", subtitle: "Used for submitting 4K and season requests", stacked: true) {
                        SecureField("API Key", text: optionalBinding(\.seerrApiKey))
                            .cinlumFieldStyle()
                            .frame(maxWidth: fieldWidth(tv: 600))
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "MDBList API Key", subtitle: "IMDb, Rotten Tomatoes, Metacritic & Letterboxd scores", stacked: true) {
                        SecureField("API Key", text: optionalBinding(\.mdblistApiKey))
                            .cinlumFieldStyle()
                            .frame(maxWidth: fieldWidth(tv: 600))
                    }
                }
            }

            settingsCard(title: "Trackers & Scrobbling") {
                VStack(spacing: 0) {
                    settingsRow(title: "Trakt", subtitle: "Client ID for catalogs and optional access token", stacked: true) {
                        TextField("Client ID", text: optionalBinding(\.traktClientId)).cinlumFieldStyle().frame(maxWidth: fieldWidth(tv: 540))
                        SecureField("Access Token", text: optionalBinding(\.traktToken)).cinlumFieldStyle().frame(maxWidth: fieldWidth(tv: 540))
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "Simkl", subtitle: "Saved preference only. This build does not sync with this service.", stacked: true) {
                        SecureField("Saved token", text: optionalBinding(\.simklToken))
                            .cinlumFieldStyle().frame(maxWidth: fieldWidth(tv: 540))
                        if appState.settings.simklToken != nil {
                            Button("Remove Saved Token", role: .destructive) { appState.settings.simklToken = nil }
                        }
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "MyAnimeList", subtitle: "Saved preference only. This build does not sync with this service.", stacked: true) {
                        SecureField("Saved token", text: optionalBinding(\.malToken))
                            .cinlumFieldStyle().frame(maxWidth: fieldWidth(tv: 540))
                        if appState.settings.malToken != nil {
                            Button("Remove Saved Token", role: .destructive) { appState.settings.malToken = nil }
                        }
                    }
                    Divider().opacity(0.35).padding(.leading, 14)
                    settingsRow(title: "AniList", subtitle: "Anime tracking & trending", stacked: true) {
                        SecureField("Access Token", text: optionalBinding(\.anilistToken)).cinlumFieldStyle().frame(maxWidth: fieldWidth(tv: 540))
                    }
                }
            }
        }
    }

    private var shortcutsSection: some View {
        settingsCard(title: "Player Keyboard Shortcuts") {
            VStack(spacing: 0) {
                ForEach(Array(appState.settings.hotkeys.enumerated()), id: \.element.action) { idx, hk in
                    HStack {
                        Text(hk.action.replacingOccurrences(of: "_", with: " ").capitalized)
                            .font(.system(size: CinlumLayout.tv(13.5, 30), weight: .medium))
                        Spacer()
                        Text(hk.key)
                            .font(.system(size: CinlumLayout.tv(12, 24), weight: .semibold, design: .monospaced))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 4)
                            .background(.white.opacity(0.08), in: RoundedRectangle(cornerRadius: 6))
                            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.white.opacity(0.14)))
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    if idx < appState.settings.hotkeys.count - 1 {
                        Divider().opacity(0.3).padding(.leading, 14)
                    }
                }
            }
        }
    }

    private func importSettings(_ json: String) {
        do {
            appState.settings = try appState.engine.importSettingsJson(json: json)
            importJSON = ""
            exportedJSON = nil
            exportStatus = "Settings imported successfully."
        } catch { exportStatus = error.userFacingMessage }
    }

    private var dataSection: some View {
        VStack(alignment: .leading, spacing: 18) {
            settingsCard(title: "Offline Downloads") {
                settingsRow(title: "Download Folder", subtitle: "Leave empty to use default App Support folder", stacked: true) {
                    TextField("Default", text: $appState.settings.downloadDirectory)
                        .cinlumFieldStyle()
                        .frame(maxWidth: fieldWidth(tv: 600))
                }
            }

            settingsCard(title: "Settings Backup") {
                VStack(alignment: .leading, spacing: 12) {
                    if PlatformPasteboard.isSupported {
                        CinlumLayout.adaptiveRow(spacing: 12) {
                            Button {
                                do {
                                    let json = try appState.engine.exportSettingsJson()
                                    PlatformPasteboard.copy(json)
                                    exportStatus = "Settings JSON copied to clipboard."
                                } catch { exportStatus = error.userFacingMessage }
                            } label: {
                                Label("Export JSON to Clipboard", systemImage: "square.and.arrow.up")
                            }
                            .cinlumProminent()
                            .cinlumControlTint(accentColor)

                            Button {
                                guard let json = PlatformPasteboard.readString() else {
                                    exportStatus = "Clipboard does not contain text."
                                    return
                                }
                                importSettings(json)
                            } label: {
                                Label("Import JSON from Clipboard", systemImage: "square.and.arrow.down")
                            }
                            .buttonStyle(.bordered)
                        }
                    } else {
                        Button("Show Settings JSON") {
                            do { exportedJSON = try appState.engine.exportSettingsJson() }
                            catch { exportStatus = error.userFacingMessage }
                        }
                        if let exportedJSON {
                            ScrollView {
                                Text(verbatim: exportedJSON).font(.caption.monospaced()).fixedSize(horizontal: false, vertical: true)
                            }.frame(height: 300).focusable()
                            Button("Hide Settings JSON") { self.exportedJSON = nil }
                        }
                        TextField("Enter settings JSON", text: $importJSON).cinlumFieldStyle()
                        Button("Import Settings JSON") {
                            importSettings(importJSON)
                        }.disabled(importJSON.isEmpty)
                    }
                    if let status = exportStatus {
                        Text(status)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(14)
            }
        }
    }

    // MARK: - Reusable Card & Row Helpers

    private func settingsCard<Content: View>(title: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title.uppercased())
                .font(.system(size: CinlumLayout.tv(11, 23), weight: .bold))
                .foregroundStyle(.secondary)
                .padding(.leading, 4)

            content()
                .background(surfaceColor, in: RoundedRectangle(cornerRadius: 14))
                .overlay(
                    RoundedRectangle(cornerRadius: 14)
                        .strokeBorder(.white.opacity(0.07), lineWidth: 1)
                )
        }
    }

    @ViewBuilder private func settingsRow<Control: View>(
        title: String,
        subtitle: String,
        stacked: Bool = false,
        @ViewBuilder control: () -> Control
    ) -> some View {
        #if os(iOS)
        let labels = VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.subheadline.weight(.medium))
            Text(subtitle).font(.footnote).foregroundStyle(.secondary)
        }
        ViewThatFits(in: .horizontal) {
            if !stacked {
                HStack(spacing: 8) {
                    labels.fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 0)
                    control().fixedSize(horizontal: true, vertical: false)
                }
            }
            VStack(alignment: .leading, spacing: 10) {
                labels
                control().autocorrectionDisabled().textInputAutocapitalization(.never)
            }.frame(maxWidth: .infinity, alignment: .leading)
        }.padding(14)
        #else
        HStack(spacing: 16) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: CinlumLayout.tv(13.5, 30), weight: .medium))
                Text(subtitle).font(.system(size: CinlumLayout.tv(11.5, 24))).foregroundStyle(.secondary)
            }
            Spacer()
            control()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, CinlumLayout.tv(11, 24))
        #endif
    }

    private func optionalBinding(_ keyPath: WritableKeyPath<AppSettings, String?>) -> Binding<String> {
        Binding(
            get: { appState.settings[keyPath: keyPath] ?? "" },
            set: { appState.settings[keyPath: keyPath] = $0.isEmpty ? nil : $0 }
        )
    }
}

struct BufferAheadPicker: View {
    @Binding var target: CacheAhead

    var body: some View {
        Picker("Buffer ahead", selection: $target) {
            Text("Automatic").tag(CacheAhead.automatic)
            Text("30 seconds").tag(CacheAhead.thirtySeconds)
            Text("1 minute").tag(CacheAhead.oneMinute)
            Text("2 minutes").tag(CacheAhead.twoMinutes)
            Text("5 minutes").tag(CacheAhead.fiveMinutes)
        }
    }
}
