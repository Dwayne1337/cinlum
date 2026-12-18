import SwiftUI

struct AddServerSheet: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    @State private var auth = ServerAuthSession()
    @State private var selectedTab = 0 // 0: Plex, 1: Jellyfin, 2: Emby

    #if os(tvOS)
    private enum Field { case server, username, password, pin }
    @FocusState private var focusedField: Field?
    private func prompt(_ label: String, _ field: Field) -> Text {
        Text(label).foregroundColor(focusedField == field ? .black.opacity(0.82) : .white.opacity(0.82))
    }
    #endif
    #if !os(macOS)
    @State private var serverUrl = ""
    #else
    @State private var serverUrl = "http://localhost:8096"
    #endif
    @State private var username = ""
    @State private var password = ""
    @State private var discovered: [DiscoveredServer] = []
    @State private var discoveredAddress: String?
    @State private var statusMessage: String?
    @State private var errorMessage: String?

    var body: some View {
        Group {
            #if os(tvOS)
            TVServerSetup(provider: $selectedTab) { form }
            #elseif os(iOS)
            mobileSetup
            #else
            compactSetup
            #endif
        }
        .onChange(of: appState.profileRevision) { _, _ in
            cancelAuth()
            errorMessage = nil
            statusMessage = nil
            password = ""
        }
        .onChange(of: selectedTab) { _, _ in
            cancelAuth()
            errorMessage = nil
            statusMessage = nil
            password = ""
            if serverUrl == discoveredAddress { serverUrl = "" }
            discoveredAddress = nil
            discovered = []
        }
        .task {
            guard let account = appState.editingPlexAccount else { return }
            appState.editingPlexAccount = nil
            auth.isPollingPlex = true
            auth.task = Task {
                defer { if !Task.isCancelled { auth.isPollingPlex = false } }
                do {
                    let link = try await appState.engine.editPlexLink(ownerId: account.id)
                    try Task.checkCancellation()
                    auth.plexLink = link
                } catch {
                    if !Task.isCancelled { errorMessage = error.userFacingMessage }
                }
            }
        }
        .onDisappear { cancelAuth() }
    }

    private func cancelAuth() {
        auth.cancel()
    }

    #if !os(tvOS)
    private var providerPicker: some View {
        Picker("Server Type", selection: $selectedTab) {
            Text("Plex").tag(0)
            Text("Jellyfin").tag(1)
            Text("Emby").tag(2)
        }
        .pickerStyle(.segmented)
    }
    #endif

    #if os(iOS)
    private var mobileSetup: some View {
        GeometryReader { space in
            ScrollView {
                VStack(spacing: 24) {
                    Text("Connect Media Server")
                        .cinlumText(.page)
                        .multilineTextAlignment(.center)
                    providerPicker
                    form
                }
                .frame(maxWidth: 440)
                .padding(24)
                .frame(maxWidth: .infinity, minHeight: space.size.height)
            }
            .clipped()
            .scrollBounceBehavior(.basedOnSize)
            .scrollDismissesKeyboard(.interactively)
        }
        .toolbar(.hidden, for: .navigationBar)
        .safeAreaInset(edge: .top, spacing: 0) {
            HStack {
                Button("Close") { dismiss() }.frame(minHeight: 44)
                Spacer()
            }
            .padding(.horizontal, CinlumLayout.inset)
        }
        .background(CinlumTheme.background(for: appState.settings.themeMode))
    }
    #elseif os(macOS)
    private var compactSetup: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack {
                Text("Connect Media Server").font(.title2.bold())
                Spacer()
                Button("Close") { dismiss() }
            }

            providerPicker

            ScrollView {
                VStack(alignment: .leading, spacing: 18) { form }
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .padding(24)
        .frame(maxWidth: 500)
        .frame(width: 500, height: 540)
    }
    #endif

    @ViewBuilder private var form: some View {
        if selectedTab == 0 {
            if let link = auth.plexLink {
                plexMembers(link)
            } else {
                plexSection
            }
        } else {
            jellyfinEmbySection(isEmby: selectedTab == 2)
        }
        if let msg = statusMessage {
            Text(msg).font(.callout).foregroundStyle(.green)
        }
        if let err = errorMessage {
            Text(err).font(.callout).foregroundStyle(.red)
        }
    }

    private var plexSection: some View {
        #if os(tvOS)
        VStack(alignment: .leading, spacing: 32) {
            if let pin = auth.plexPin {
                Text("Scan with your phone to sign in.")
                if let image = QRCodeRenderer.makeImage(from: pin.authUrl) {
                    Image(platformImage: image).resizable().interpolation(.none)
                        .frame(width: 300, height: 300).padding(24).background(.white, in: RoundedRectangle(cornerRadius: 20))
                }
                Button("Cancel") { cancelAuth() }
            } else {
                Text("Sign in on your phone to bring your Plex libraries and profiles to this Apple TV.")
                    .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Button { startPlexAuth() } label: {
                    Label(auth.isPollingPlex ? "Getting code…" : "Sign in with Plex", systemImage: "qrcode")
                }
                .disabled(auth.isPollingPlex)
            }
        }
        #else
        VStack(spacing: 20) {
            if let pin = auth.plexPin {
                VStack(spacing: 14) {
                    ProgressView()
                        .controlSize(.regular)
                    Text("Finish signing in to Plex in your browser")
                        .font(.headline)
                    Text("After signing in, choose the Plex profile to add to Home.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                    VStack(spacing: 16) {
                        Button {
                            if let url = URL(string: pin.authUrl) { PlatformURL.open(url) }
                        } label: {
                            Label("Re-open Browser", systemImage: "safari").frame(maxWidth: .infinity)
                        }
                        .cinlumProminent()
                        Button(role: .cancel) { cancelAuth() } label: {
                            Text("Cancel").frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.large)
                    }
                    .padding(.top, 6)
                }
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
            } else {
                Text("Sign in to find your Plex servers and shared libraries, then choose a Plex Home profile.")
                    .multilineTextAlignment(.center)
                    .foregroundStyle(.secondary)
                Button {
                    startPlexAuth()
                } label: {
                    Label(auth.isPollingPlex ? "Connecting…" : "Sign In with Plex", systemImage: "safari.fill")
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                }
                .cinlumProminent()
                .cinlumControlTint(CinlumTheme.accent(from: appState.settings.accentHex))
                .disabled(auth.isPollingPlex)
            }
        }
        #endif
    }

    private func jellyfinEmbySection(isEmby: Bool) -> some View {
        VStack(alignment: .leading, spacing: CinlumLayout.tv(12, 28)) {
            HStack(spacing: CinlumLayout.tv(8, 24)) {
                #if os(tvOS)
                TextField("Server URL", text: $serverUrl, prompt: prompt("Server URL", .server))
                    .cinlumFieldStyle().focused($focusedField, equals: .server)
                #else
                TextField("Server URL", text: $serverUrl).cinlumFieldStyle()
                    #if os(iOS)
                    .keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    #endif
                #endif
                Button("Scan LAN") {
                    auth.scanTask?.cancel()
                    auth.scanTask = Task {
                        let results = (try? await appState.engine.discoverLocalJellyfinServers()) ?? []
                        guard !Task.isCancelled else { return }
                        let servers = Self.matchingServers(results, isEmby: isEmby)
                        discovered = servers
                        statusMessage = servers.isEmpty ? "No \(isEmby ? "Emby" : "Jellyfin") servers found. Enter the server URL instead." : nil
                    }
                }
                #if os(iOS)
                .buttonStyle(.bordered)
                .controlSize(.large)
                .fixedSize(horizontal: true, vertical: false)
                #endif
            }

            #if os(iOS)
            Text("Enter the full URL, including http:// or https:// and the port. Scanning requires local network access.")
                .font(.footnote).foregroundStyle(.secondary)
            #endif
            if !discovered.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack {
                        ForEach(discovered, id: \.address) { srv in
                            Button("\(srv.name) (\(srv.address))") {
                                discoveredAddress = srv.address
                                serverUrl = srv.address
                            }
                            .buttonStyle(.bordered)
                        }
                    }
                }
            }

            #if os(tvOS)
            Text("Include http:// or https:// and the port, if required.")
                .font(.system(size: 24)).foregroundStyle(.secondary)
            TextField("Username", text: $username, prompt: prompt("Username", .username))
                .cinlumFieldStyle().focused($focusedField, equals: .username)
            SecureField("Password", text: $password, prompt: prompt("Password", .password))
                .cinlumFieldStyle().focused($focusedField, equals: .password)
            #else
            TextField("Username", text: $username).cinlumFieldStyle()
                #if os(iOS)
                .textContentType(.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                #endif
            SecureField("Password", text: $password).cinlumFieldStyle()
            #endif

            #if os(iOS)
            let actions = AnyLayout(VStackLayout(spacing: 16))
            #else
            let actions = AnyLayout(HStackLayout(spacing: CinlumLayout.tv(8, 32)))
            #endif
            actions {
                Button {
                    connectJellyfin(isEmby: isEmby)
                } label: {
                    Text(auth.isConnecting ? "Connecting…" : "Connect")
                        #if os(iOS)
                        .frame(maxWidth: .infinity)
                        #endif
                }
                .cinlumProminent()
                .disabled(serverUrl.isEmpty || username.isEmpty || auth.isConnecting || auth.quickConnect != nil)

                if !isEmby {
                    Button { startQuickConnect() } label: {
                        Text("Quick Connect")
                            #if os(iOS)
                            .frame(maxWidth: .infinity)
                            #endif
                    }
                    .buttonStyle(.bordered)
                    #if os(iOS)
                    .controlSize(.large)
                    #endif
                    .disabled(serverUrl.isEmpty || auth.isConnecting || auth.quickConnect != nil)
                }
            }

            if let qc = auth.quickConnect {
                Button("Cancel Quick Connect") { cancelAuth() }
                HStack {
                    Text("Quick Connect Code: \(qc.code)")
                        .font(.system(.title3, design: .monospaced).bold())
                    Spacer()
                    ProgressView().scaleEffect(0.75)
                }
                .padding(10)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 10))
            }
        }
    }

    private func plexMembers(_ link: PlexLink) -> some View {
        VStack(alignment: .leading, spacing: CinlumLayout.tv(14, 30)) {
            Text("Choose a profile for \(link.accountName())").font(.headline)
            Text("This profile stays connected alongside your other servers. Change it in Settings → Servers.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let member = auth.protectedMember {
                #if os(tvOS)
                SecureField("PIN for \(member.name)", text: $auth.memberPIN, prompt: prompt("PIN for \(member.name)", .pin))
                    .cinlumFieldStyle().focused($focusedField, equals: .pin)
                #else
                SecureField("PIN for \(member.name)", text: $auth.memberPIN).cinlumFieldStyle()
                #endif
                #if os(iOS)
                VStack(spacing: 16) {
                    Button { select(member, from: link) } label: {
                        Text("Unlock").frame(maxWidth: .infinity)
                    }
                    .cinlumProminent()
                    .disabled(auth.memberPIN.isEmpty)
                    Button {
                        auth.protectedMember = nil
                        auth.memberPIN = ""
                        errorMessage = nil
                    } label: { Text("Back").frame(maxWidth: .infinity) }
                    .buttonStyle(.bordered)
                    .controlSize(.large)
                }
                #else
                HStack {
                    Button("Unlock") { select(member, from: link) }.disabled(auth.memberPIN.isEmpty)
                    Button("Back") { auth.protectedMember = nil; auth.memberPIN = ""; errorMessage = nil }
                }
                #endif
            } else {
                ForEach(link.profiles(), id: \.id) { member in
                    Button {
                        errorMessage = nil
                        if member.isPinProtected { auth.protectedMember = member }
                        else { select(member, from: link) }
                    } label: {
                        HStack {
                            ProfileAvatar(identity: member.id, url: member.avatarUrl)
                            Text(member.name)
                            Spacer()
                            if member.isPinProtected { Image(systemName: "lock.fill") }
                        }
                        #if os(iOS)
                        .padding(.vertical, 8)
                        .contentShape(Rectangle())
                        #endif
                    }
                    #if os(iOS)
                    .buttonStyle(.bordered)
                    #endif
                }
            }
            if auth.isConnecting { ProgressView("Connecting…") }
        }
        .disabled(auth.isConnecting)
    }

    private func select(_ member: UserProfile, from link: PlexLink) {
        guard !auth.isConnecting else { return }
        auth.isConnecting = true
        errorMessage = nil
        let pin = auth.memberPIN.isEmpty ? nil : auth.memberPIN
        auth.memberPIN = ""
        let revision = appState.profileRevision
        auth.task = Task {
            do {
                try await appState.engine.selectPlexMember(link: link, memberId: member.id, pin: pin)
                guard appState.didConnectServer(revision: revision) else { return }
                dismiss()
            } catch {
                guard revision == appState.profileRevision else { return }
                appState.refreshLocalState()
                guard !Task.isCancelled else { return }
                auth.isConnecting = false
                errorMessage = error.userFacingMessage
            }
        }
    }

    private func startPlexAuth() {
        cancelAuth()
        errorMessage = nil
        auth.isPollingPlex = true
        auth.task = Task {
            do {
                try Task.checkCancellation()
                let pin = try await appState.engine.plexStartPinAuth()
                try Task.checkCancellation()
                auth.plexPin = pin
                #if !os(tvOS)
                if let url = URL(string: pin.authUrl) { PlatformURL.open(url) }
                #endif
                for _ in 0..<180 {
                    if !auth.isPollingPlex || auth.plexPin == nil { return }
                    try await Task.sleep(nanoseconds: 1_000_000_000)
                    if let link = try await appState.engine.pollPlexLink(pinId: pin.pinId) {
                        try Task.checkCancellation()
                        auth.isPollingPlex = false
                        auth.plexPin = nil
                        auth.plexLink = link
                        return
                    }
                }
                guard !Task.isCancelled else { return }
                cancelAuth()
                errorMessage = "Code expired. Try again."
            } catch {
                guard !Task.isCancelled else { return }
                cancelAuth()
                errorMessage = error.userFacingMessage
            }
        }
    }

    static func matchingServers(_ servers: [DiscoveredServer], isEmby: Bool) -> [DiscoveredServer] {
        servers.filter { $0.serverType == (isEmby ? .emby : .jellyfin) }
    }

    private func connectJellyfin(isEmby: Bool) {
        cancelAuth()
        errorMessage = nil
        let revision = appState.profileRevision
        auth.isConnecting = true
        auth.task = Task {
            // cancelAuth resets this flag itself. A cancelled task no longer owns the form.
            defer { if !Task.isCancelled { auth.isConnecting = false } }
            do {
                let srv = try await appState.engine.connectJellyfinOrEmby(
                    baseUrl: serverUrl,
                    username: username,
                    password: password,
                    serverType: isEmby ? .emby : .jellyfin
                )
                guard appState.didConnectServer(revision: revision) else { return }
                statusMessage = "Connected to \(srv.name)!"
                dismiss()
            } catch {
                guard revision == appState.profileRevision else { return }
                appState.refreshLocalState()
                guard !Task.isCancelled else { return }
                cancelAuth()
                errorMessage = error.userFacingMessage
            }
        }
    }

    private func startQuickConnect() {
        cancelAuth()
        errorMessage = nil
        let address = serverUrl
        auth.isConnecting = true
        let revision = appState.profileRevision
        auth.task = Task {
            defer { if !Task.isCancelled { auth.isConnecting = false } }
            do {
                let qc = try await appState.engine.jellyfinStartQuickConnect(baseUrl: address)
                try Task.checkCancellation()
                guard revision == appState.profileRevision else { return }
                auth.isConnecting = false
                auth.quickConnect = qc
                for _ in 0..<60 {
                    try await Task.sleep(nanoseconds: 2_000_000_000)
                    guard revision == appState.profileRevision else { return }
                    if let srv = try await appState.engine.jellyfinPollQuickConnect(baseUrl: address, secret: qc.secret) {
                        guard appState.didConnectServer(revision: revision) else { return }
                        statusMessage = "Connected via Quick Connect to \(srv.name)!"
                        dismiss()
                        return
                    }
                }
                guard !Task.isCancelled else { return }
                cancelAuth()
                errorMessage = "Code expired. Try again."
            } catch {
                guard revision == appState.profileRevision else { return }
                appState.refreshLocalState()
                guard !Task.isCancelled else { return }
                cancelAuth()
                errorMessage = error.userFacingMessage
            }
        }
    }
}

struct ProfileSwitcherSheet: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    @State private var newProfileName = ""
    @State private var pinPromptProfile: UserProfile?
    @State private var enteredPin = ""
    @State private var qrProfile: UserProfile?
    @State private var errorMsg: String?
    @State private var isSwitching = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("Cinlum Profiles").font(.title2.bold())
                Spacer()
                Button("Done") { dismiss() }.fixedSize()
            }

            Text("Each profile has its own servers and settings on this device. Choose Plex members in Settings → Servers.")
                .font(.subheadline)
                .foregroundStyle(.secondary)

            List(appState.profiles, id: \.id) { profile in
                HStack {
                    ProfileAvatar(identity: "local-" + profile.id, url: profile.avatarUrl)
                    VStack(alignment: .leading) {
                        HStack {
                            Text(profile.name).fontWeight(.semibold)
                            if profile.isPinProtected { Image(systemName: "lock.fill").font(.caption) }
                        }
                        if profile.isActive {
                            Text("Active Profile").font(.caption).foregroundStyle(.green)
                        }
                    }
                    Spacer()
                    Button { qrProfile = profile } label: { Image(systemName: "qrcode") }
                        .buttonStyle(.plain)
                        .help("Show Profile Link")
                    if !profile.isActive {
                        Button("Switch") {
                            if profile.id != appState.pendingLinkProfile?.id { appState.cancelPendingLink() }
                            enteredPin = ""
                            if profile.isPinProtected {
                                pinPromptProfile = profile
                            } else {
                                switchTo(profile, pin: nil)
                            }
                        }
                        .buttonStyle(.bordered)
                    }
                }
            }
            #if os(iOS)
            .listStyle(.plain)
            #else
            .frame(height: CinlumLayout.tv(200, 480))
            #endif

            if pinPromptProfile == nil {
                HStack {
                    TextField("New profile name", text: $newProfileName)
                        .cinlumFieldStyle()
                        .onSubmit { createProfile() }
                    Button("Add Profile") { createProfile() }
                        .cinlumProminent()
                        .disabled(newProfileName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }

            if let target = pinPromptProfile {
                HStack {
                    SecureField("PIN for \(target.name)", text: $enteredPin)
                        .cinlumFieldStyle()
                    Button("Cancel") {
                        appState.cancelPendingLink()
                        pinPromptProfile = nil
                        enteredPin = ""
                        errorMsg = nil
                    }
                    Button("Unlock") { switchTo(target, pin: enteredPin) }
                        .cinlumProminent()
                }
            }

            if let err = errorMsg {
                Text(err).font(.caption).foregroundStyle(.red)
            }
        }
        .disabled(isSwitching)
        .onAppear { pinPromptProfile = appState.pendingLinkProfile }
        .padding(22)
        .cinlumSheetSize(width: CinlumLayout.tv(460, 1100))
        .sheet(item: $qrProfile) { p in
            DeepLinkQRSheet(
                title: "Profile: \(p.name)",
                link: appState.engine.buildProfileDeepLink(profileName: p.name)
            )
        }
    }

    private func createProfile() {
        guard !isSwitching else { return }
        do {
            let profile = try appState.engine.createProfile(name: newProfileName, avatarUrl: nil, plexHomeUuid: nil, pin: nil)
            newProfileName = ""
            appState.refreshLocalState()
            switchTo(profile, pin: nil)
        } catch {
            errorMsg = error.userFacingMessage
        }
    }

    private func switchTo(_ profile: UserProfile, pin: String?) {
        guard !isSwitching else { return }
        isSwitching = true
        Task {
            defer { isSwitching = false }
            do {
                try await appState.switchProfile(identifier: profile.id, pin: pin)
                pinPromptProfile = nil
                enteredPin = ""
                errorMsg = nil
                dismiss()
                await appState.refreshAll()
            } catch {
                enteredPin = ""
                errorMsg = error.userFacingMessage
            }
        }
    }
}
