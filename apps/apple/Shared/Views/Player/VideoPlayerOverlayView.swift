import SwiftUI
import AVFoundation
#if os(iOS)
import AVKit
#endif

struct VideoPlayerOverlayView: View {
    let item: MediaItem
    let session: PlaybackSessionInfo
    let detail: MediaDetail?
    let reporter: PlaybackReporter
    let videoID: UUID

    @Environment(\.scenePhase) private var scenePhase
    @EnvironmentObject private var appState: AppState
    @StateObject private var player = VideoPlayerEngine()

    #if os(iOS)
    @AppStorage("automaticPiP") private var automaticPiP = true
    @StateObject private var pip = PictureInPictureState()
    private var allowsPiP: Bool {
        automaticPiP && AVPictureInPictureController.isPictureInPictureSupported() && !player.audioOnly
    }
    #endif

    #if os(iOS)
    @Binding var minimized: Bool
    let thumbnail: MiniPlayerLayout
    #else
    private var minimized: Bool { false }
    #endif
    @State private var showControls = true
    @State private var zoomLabel: String?
    @State private var scrubbingMs: Double?
    @State private var hideTask: Task<Void, Never>?
    @State private var showTracksPopover = false
    @State private var showChaptersPopover = false
    @State private var showSettingsPopover = false
    @State private var showFileInfoSheet = false
    @State private var showSubtitleSearchSheet = false
    @StateObject private var subtitleDownloads = SubtitleDownloads()
    @State private var subtitleRequest = UUID()
    @State private var subtitleMessage: String?
    @State private var subtitleQuery = ""
    @State private var subtitleResults: [SubtitleSearchResult] = []

    private var controlsDisabled: Bool {
        !appState.transport(in: appState.watchTogetherState).permitsChanges
    }

    // Re-read the room when a gesture completes. A poll can lag a permission change.
    private var mayChangeTransport: Bool {
        appState.videoID == videoID && appState.transport(in: appState.engine.wtState()).permitsChanges
    }

    var body: some View {
        #if os(iOS)
        playback
            .frame(width: minimized ? thumbnail.size.width : nil, height: minimized ? thumbnail.size.height : nil)
            .clipShape(RoundedRectangle(cornerRadius: minimized ? 16 : 0))
            .contentShape(Rectangle())
            .shadow(color: .black.opacity(minimized ? 0.35 : 0), radius: 10, y: 4)
            .padding(.trailing, minimized ? thumbnail.trailingInset : 0)
            .padding(.bottom, minimized ? thumbnail.bottomInset : 0)
            .background { if !minimized { Color.black.ignoresSafeArea() } }
        #else
        playback
        #endif
    }

    private var playback: some View {
        ZStack {
            Color.black.ignoresSafeArea()

            // Ambient lighting glow when enabled
            if !minimized && appState.settings.ambientLighting {
                RadialGradient(
                    colors: [CinlumTheme.accent(from: appState.settings.accentHex).opacity(0.28), .clear],
                    center: .center,
                    startRadius: 120,
                    endRadius: 680
                )
                .ignoresSafeArea()
            }

            Group {
                #if os(macOS)
                if player.usesMpvBackend {
                    MpvVideoSurfaceView(mpvLayer: player.mpvBackend.glLayer)
                } else {
                    NativeVideoSurfaceView(player: player.avPlayer, zoom: player.videoZoom)
                }
                #elseif os(iOS)
                if player.audioOnly {
                    VStack(spacing: 12) {
                        Image(systemName: "waveform").font(.largeTitle)
                        Text("Audio only").font(.headline)
                    }.foregroundStyle(.secondary).offset(y: -90)
                } else if player.usesMpvBackend {
                    MobileVideoSurface(layer: player.mpvBackend.layer)
                } else {
                    NativeVideoSurfaceView(pip: pip, automaticPiP: allowsPiP, player: player.avPlayer, fit: minimized ? .fit : player.videoFit)
                        .scaleEffect(minimized ? 1 : player.videoZoom)
                        .clipped()
                }
                #else
                NativeVideoSurfaceView(player: player.avPlayer, fit: player.videoFit,
                    refreshRateMatching: appState.settings.refreshRateMatching)
                    .scaleEffect(player.videoZoom)
                    .clipped()
                #endif
            }
            .ignoresSafeArea()
            #if os(iOS)
            .allowsHitTesting(false)
            #endif
            #if os(tvOS)
            .focusable(!showControls)
            .onMoveCommand { direction in
                if direction == .left { seekFromControls(to: player.currentTimeMs - 10_000) }
                if direction == .right { seekFromControls(to: localTarget(player.currentTimeMs, offset: 10_000, duration: player.durationMs)) }
                showControls = true
                scheduleControlsHide()
            }
            #endif
            #if !os(iOS)
            .onTapGesture { toggleControls() }
            .onTapGesture(count: 2) {
                PlatformWindow.toggleFullscreen()
            }
            #endif
            #if os(macOS)
            .gesture(
                MagnificationGesture()
                    .onChanged { scale in
                        player.setZoom(scale)
                    }
            )
            #endif

            #if os(iOS)
            if !minimized {
                PlayerTouchSurface(player: player, tap: toggleControls,
                    seek: { seekFromControls(to: player.currentTimeMs + $0) },
                    touching: { active in
                        if active { hideTask?.cancel() } else { scheduleControlsHide() }
                    }, zoomLabel: $zoomLabel)
                    .ignoresSafeArea()
            }
            #endif

            // Buffering / Error indicator
            if let err = player.playbackError, !minimized {
                VStack(spacing: 12) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 36))
                        .foregroundStyle(.yellow)
                    Text("Playback Error")
                        .font(.headline)
                        .foregroundStyle(.white)
                    Text(err)
                        .font(.subheadline)
                        .foregroundStyle(.white.opacity(0.8))
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: CinlumLayout.tv(420, 1000))
                    if !player.usesMpvBackend {
                        Button("Try Again") { player.retryPlayback() }
                            .cinlumProminent()
                    }
                    Button("Close Player") {
                        player.stop()
                        appState.closeVideoPlayer(video: videoID)
                    }
                    .cinlumProminent()
                }
                .padding(24)
                .background(.black.opacity(0.82), in: RoundedRectangle(cornerRadius: 16))
            } else if player.isBuffering {
                ProgressView()
                    .controlSize(.large)
                    .tint(.white)
            }

            // OSD Toast
            if let toast = zoomLabel ?? player.osdToast, !minimized {
                VStack {
                    Text(toast)
                        .monospacedDigit()
                        .font(.system(size: CinlumLayout.tv(13, 26), weight: .semibold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                        .background(Color(white: 0.12), in: RoundedRectangle(cornerRadius: 8))
                        .padding(.top, 76)
                    Spacer()
                }
                .allowsHitTesting(false)
                .zIndex(zoomLabel == nil ? 0 : 1)
                .transition(.opacity.combined(with: .scale(scale: 0.95)))
            }

            // Skip Intro / Credits pill
            if let marker = player.activeMarker, player.playbackError == nil, !minimized {
                VStack {
                    Spacer()
                    HStack {
                        Spacer()
                        Button {
                            guard mayChangeTransport else { return }
                            player.skipActiveMarker()
                            broadcastSeek()
                        } label: {
                            Label(
                                player.autoSkipCountdown.map { "\(marker.kind.skipLabel) (\($0))" } ?? marker.kind.skipLabel,
                                systemImage: "forward.end.fill"
                            )
                            .font(.system(size: CinlumLayout.tv(14, 28), weight: .bold))
                            .foregroundStyle(.black)
                            .padding(.horizontal, 18)
                            .padding(.vertical, 10)
                            .background(.white, in: Capsule())
                            .shadow(radius: 10)
                        }
                        .buttonStyle(.plain)
                        .disabled(controlsDisabled)
                        .padding(.trailing, 32)
                        .padding(.bottom, showControls ? 130 : 36)
                        if player.autoSkipCountdown != nil {
                            Button("Keep Watching") { player.dismissSkipMarker() }
                                #if !os(tvOS)
                                .buttonStyle(.plain).foregroundStyle(.white)
                                #endif
                                .padding(.trailing, 32).padding(.bottom, showControls ? 130 : 36)
                        }
                    }
                }
                .zIndex(20)
            }

            // Controls HUD
            #if os(iOS)
            if minimized { miniControls }
            #endif
            if !minimized && showControls && player.playbackError == nil {
                #if os(iOS)
                phoneControls
                #else
                VStack(spacing: 0) {
                    topBar
                    Spacer()
                    bottomBar
                }
                .background(
                    VStack {
                        #if os(tvOS)
                        LinearGradient(colors: [.black.opacity(0.90), .black.opacity(0.68), .clear], startPoint: .top, endPoint: .bottom)
                            .frame(height: 270)
                        Spacer()
                        LinearGradient(colors: [.clear, .black.opacity(0.70), .black.opacity(0.95)], startPoint: .top, endPoint: .bottom)
                            .frame(height: 375)
                        #else
                        LinearGradient(colors: [.black.opacity(0.75), .clear], startPoint: .top, endPoint: .bottom)
                            .frame(height: 110)
                        Spacer()
                        LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: .top, endPoint: .bottom)
                            .frame(height: 150)
                        #endif
                    }
                    .ignoresSafeArea()
                    .allowsHitTesting(false)
                )
                .transition(.opacity)
                #endif
            }
        }
        #if os(iOS)
        .onChange(of: minimized, initial: true) { _, value in player.setThumbnail(value) }
        .statusBarHidden(!minimized && !showControls)
        .persistentSystemOverlays(minimized || showControls ? .automatic : .hidden)
        .cinlumPopoverOrSheet(isPresented: $showTracksPopover) { nativeTracks }
        .cinlumPopoverOrSheet(isPresented: $showSettingsPopover) { playbackSettingsPopover }
        .cinlumPopoverOrSheet(isPresented: $showChaptersPopover) { chaptersPopover }
        // Pausing, seeking and buffering all leave the foreground player visible.
        .onChange(of: scenePhase == .active && !pip.presenting, initial: true) { _, visible in
            guard appState.videoID == videoID else { return }
            UIApplication.shared.isIdleTimerDisabled = visible
        }
        .onChange(of: player.isPlaying) { _, playing in
            if !playing { showControls = true }
            scheduleControlsHide()
        }
        .onChange(of: player.isBuffering) { _, _ in scheduleControlsHide() }
        .onChange(of: showTracksPopover || showSettingsPopover || showChaptersPopover || showFileInfoSheet || showSubtitleSearchSheet) { _, _ in scheduleControlsHide() }
        .environment(\.colorScheme, .dark)
        #endif
        .onAppear {
            guard appState.videoID == videoID else { return }
            var initial = session
            var settings = appState.settings
            #if os(iOS)
            player.automaticPiP = allowsPiP
            #endif
            let preference = settings.rememberTracksPerTitle
                ? try? appState.engine.getScopedTrackPref(itemKey: trackKey) : nil
            if let pref = preference {
                if initial.audioStreams.contains(where: { $0.id == pref.audioStreamId }) {
                    for i in initial.audioStreams.indices {
                        initial.audioStreams[i].isSelected = initial.audioStreams[i].id == pref.audioStreamId
                    }
                }
                if pref.plexSubtitleID == nil,
                   pref.subtitleStreamId == nil || initial.subtitleStreams.contains(where: { $0.id == pref.subtitleStreamId }) {
                    for i in initial.subtitleStreams.indices {
                        initial.subtitleStreams[i].isSelected = initial.subtitleStreams[i].id == pref.subtitleStreamId
                    }
                }
                settings.playbackDefaults.audioDelayMs = pref.audioDelayMs
                settings.playbackDefaults.subtitleDelayMs = pref.subtitleDelayMs
            }
            player.load(
                session: initial,
                settings: settings,
                version: detail?.versions.first { $0.id == session.versionId },
                isEpisode: item.mediaType == .episode,
                durationMs: item.durationMs,
                roomStart: { appState.roomStart(for: videoID) },
                preferredTracks: preference,
                permitsAutoSkip: { appState.permitsAutomaticSkip(video: videoID) },
                onAutoSkip: { position in
                    if appState.videoID == videoID, appState.canControlRoom {
                        appState.engine.wtSeek(positionMs: position)
                    }
                },
                onActivity: reporter.activity,
                onProgress: reporter.report,
                onEnded: {
                    if appState.settings.autoPlayNext, let next = session.nextItem,
                       VideoAuthority(appState.engine.wtState()).permitsAdvance {
                        Task { await appState.advanceVideo(next, from: videoID) }
                    }
                }
            )
            if let warning = appState.roomSharingWarning { player.showToast(warning) }
            scheduleControlsHide()
        }
        .onReceive(player.subtitlePreferenceChanged) { rememberTracks() }
        .onReceive(player.$currentTimeMs) { position in
            appState.sampleRoomPosition(position, video: videoID)
        }
        .onChange(of: player.roomPhase) { _, phase in
            appState.updateRoomPlayer(phase, duration: player.durationMs, position: player.currentTimeMs, video: videoID)
        }
        .onChange(of: player.durationMs) { _, duration in
            appState.updateRoomPlayer(player.roomPhase, duration: duration, position: player.currentTimeMs, video: videoID)
        }
        .onReceive(appState.retiringVideo) { retiring in
            if retiring == videoID { player.stop() }
        }
        .onReceive(appState.videoCommands) { command in
            guard appState.videoID == videoID, player.playbackError == nil else { return }
            switch CompanionAction.resolve(command, playing: player.isPlaying, position: player.currentTimeMs, duration: player.durationMs) {
            case .toggle: togglePlayback()
            case .seek(let target): seekFromControls(to: target)
            case nil: break
            }
        }
        .onChange(of: appState.settings) { old, settings in
            player.updateSettings(settings, replacing: old)
            if old.playbackDefaults.speed != settings.playbackDefaults.speed {
                setSpeed(settings.playbackDefaults.speed)
            }
        }
        .onReceive(appState.playerMessages) { message in
            if appState.videoID == videoID { player.showToast(message) }
        }
        .onReceive(appState.roomUpdates) { update in
            let room = update.room
            #if os(iOS)
            guard scenePhase != .background || pip.presenting else { return }
            #else
            guard scenePhase != .background else { return }
            #endif
            guard appState.videoID == videoID, player.roomPhase == .ready,
                  appState.transport(in: room).followsUpdates(sleepExpired: player.sleepExpired) else { return }
            if let target = update.seekTarget(position: player.currentTimeMs, duration: player.durationMs) {
                player.seek(toMs: target)
                appState.didApplyRoomOffset(update, video: videoID)
            }
            if player.playbackSpeed != room.playbackRate { player.setSpeed(room.playbackRate) }
            if room.isPlaying != player.isPlaying { player.togglePlayPause() }
        }
        #if os(iOS)
        .task(id: scenePhase == .background && !pip.presenting && player.isPlaying) {
            guard scenePhase == .background, !pip.presenting, player.isPlaying else { return }
            // AVKit may announce the transition just after the scene backgrounds.
            // A successful start or a return to the app cancels this pause.
            if (allowsPiP || pip.starting) && !player.usesMpvBackend {
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
            }
            guard !Task.isCancelled, !pip.presenting, appState.videoID == videoID, player.isPlaying else { return }
            if appState.engine.wtState()?.isHost == true {
                togglePlayback()
            } else {
                player.togglePlayPause()
            }
        }
        #endif
        .onDisappear {
            #if os(iOS)
            pip.invalidate()
            // The next episode may already own the app-wide idle timer.
            if appState.activeVideoSession == nil || appState.videoID == videoID {
                UIApplication.shared.isIdleTimerDisabled = false
            }
            #endif
            hideTask?.cancel()
            player.stop()
            Task { await appState.finishVideo(reporter) }
        }
        #if os(macOS)
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
            player.stop()
        }
        .onContinuousHover { _ in
            if !showControls {
                withAnimation(.easeOut(duration: 0.2)) { showControls = true }
            }
            scheduleControlsHide()
        }
        #endif
        .sheet(isPresented: $showFileInfoSheet) {
            FileInfoSheetView(item: item, detail: detail, session: session, backend: player.backendName, usingHLS: player.usingHLS)
        }
        .sheet(isPresented: $showSubtitleSearchSheet, onDismiss: clearSubtitleSearch) {
            onlineSubtitleSheet
        }
        #if os(tvOS)
        .onPlayPauseCommand {
            togglePlayback()
            showControls = true
            scheduleControlsHide()
        }
        .onExitCommand { appState.closeVideoPlayer(video: videoID) }
        #else
        .focusable()
        .onKeyPress(.space) { togglePlayback(); return .handled }
        .onKeyPress(.leftArrow) { seekFromControls(to: player.currentTimeMs - 10_000); return .handled }
        .onKeyPress(.rightArrow) { seekFromControls(to: localTarget(player.currentTimeMs, offset: 10_000, duration: player.durationMs)); return .handled }
        .onKeyPress(.upArrow) { player.setVolume(player.volume + 0.1); return .handled }
        .onKeyPress(.downArrow) { player.setVolume(player.volume - 0.1); return .handled }
        .onKeyPress(.escape) { appState.closeVideoPlayer(video: videoID); return .handled }
        #endif
    }

    #if os(iOS)
    private var miniControls: some View {
        ZStack(alignment: .bottom) {
            Button {
                minimized = false
                showControls = true
                scheduleControlsHide()
            } label: {
                Color.clear.contentShape(Rectangle())
            }.accessibilityLabel("Expand player")
            HStack(spacing: 0) {
                Button(action: togglePlayback) {
                    Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .disabled(controlsDisabled)
                .accessibilityLabel(player.isPlaying ? "Pause" : "Play")
                Text(player.playbackError == nil ? item.title : "Playback Error")
                    .font(.caption.bold()).lineLimit(1).allowsHitTesting(false)
                Spacer(minLength: 0)
                closeButton
            }
            .background(LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: .top, endPoint: .bottom))
        }.buttonStyle(.plain).foregroundStyle(.white)
    }

    private var closeButton: some View {
        Button { appState.closeVideoPlayer(video: videoID) } label: {
            Image(systemName: "xmark").frame(width: 44, height: 44).contentShape(Rectangle())
        }.accessibilityLabel("Close Player")
    }

    private var phoneControls: some View {
        ZStack {
            LinearGradient(colors: [.black.opacity(0.8), .black.opacity(0.28), .black.opacity(0.28), .black.opacity(0.8)],
                           startPoint: .top, endPoint: .bottom)
                .ignoresSafeArea().allowsHitTesting(false)
            if !player.isBuffering {
                transportControls
                    .shadow(color: .black.opacity(0.8), radius: 5)
            }
            VStack {
                HStack(spacing: 10) {
                    Button {
                        hideTask?.cancel()
                        minimized = true
                    } label: {
                        Image(systemName: "chevron.down").frame(width: 44, height: 44).contentShape(Rectangle())
                            .background(.black.opacity(0.42), in: Circle())
                    }.accessibilityLabel("Minimize player")
                    VStack(alignment: .leading, spacing: 3) {
                        Text(item.title).font(.headline)
                        if let room = appState.watchTogetherState, room.isConnected {
                            Label(room.formattedCode, systemImage: "person.2.fill").font(.caption)
                        } else if let episode = item.episodeContext ?? item.grandparentTitle {
                            Text(episode).font(.caption).foregroundStyle(.white.opacity(0.85))
                        }
                    }.lineLimit(1)
                    Spacer(minLength: 0)
                    Menu {
                        Button(player.isMuted ? "Unmute" : "Mute", systemImage: player.isMuted ? "speaker.wave.2" : "speaker.slash") {
                            player.toggleMute()
                        }
                        if let next = session.nextItem {
                            Button("Next: \(next.title)", systemImage: "forward.end.fill") {
                                Task { await appState.advanceVideo(next, from: videoID) }
                            }
                            .disabled(!VideoAuthority(appState.watchTogetherState).permitsAdvance)
                        }
                        Button("Stream Info", systemImage: "info.circle") { showFileInfoSheet = true }
                    } label: {
                        Image(systemName: "ellipsis").frame(width: 44, height: 44).contentShape(Rectangle())
                            .background(.black.opacity(0.42), in: Circle())
                    }
                    .accessibilityLabel("More playback options")
                    .simultaneousGesture(TapGesture().onEnded { scheduleControlsHide() })
                    closeButton
                }
                Spacer()
                let ms = Int64(scrubbingMs ?? Double(player.currentTimeMs))
                HStack(spacing: 12) {
                    Text(formatDurationMs(ms))
                    Slider(value: Binding(get: { Double(ms) }, set: { scrubbingMs = $0 }),
                           in: 0...max(1, Double(player.durationMs))) { editing in
                        if editing { hideTask?.cancel() }
                        else if let target = scrubbingMs {
                            seekFromControls(to: Int64(target))
                            scrubbingMs = nil
                        }
                    }
                    .accessibilityLabel("Playback position")
                    .accessibilityValue(formatDurationMs(ms))
                    .disabled(controlsDisabled || player.durationMs <= 0 || player.isBuffering)
                    .tint(.white)
                    Text("−\(formatDurationMs(max(0, player.durationMs - ms)))")
                }
                .font(.caption.monospacedDigit().weight(.medium))
                .padding(.horizontal, 4)
                quickControls
            }
            .padding(.horizontal, 18).padding(.vertical, 8)
        }
        .buttonStyle(.plain).foregroundStyle(.white).transition(.opacity)
    }

    private var quickControls: some View {
        HStack(spacing: 0) {
            Button {
                let reset = player.videoFit != .fit || player.videoZoom != 1
                player.videoFit = reset ? .fit : .fill
                player.setZoom(1, notify: false)
                player.showToast(reset ? "Fit" : "Fill")
                scheduleControlsHide()
            } label: {
                Image(systemName: player.videoFit == .fit && player.videoZoom == 1
                    ? "arrow.up.left.and.arrow.down.right" : "arrow.down.right.and.arrow.up.left")
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }.accessibilityLabel(player.videoFit == .fit && player.videoZoom == 1 ? "Fill screen" : "Reset to fit")
            Spacer()
            Menu {
                ForEach([0.5, 0.75, 1, 1.25, 1.5, 1.75, 2.0], id: \.self) { speed in
                    Button(String(format: "%g×", speed)) { setSpeed(speed) }
                }
            } label: {
                Text(String(format: "%g×", player.playbackSpeed)).font(.subheadline.bold().monospacedDigit())
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }.accessibilityLabel("Playback speed")
            .disabled(controlsDisabled)
            if !player.audioOnly && AVPictureInPictureController.isPictureInPictureSupported() {
                Spacer()
                Button { pip.start(player) } label: {
                    if pip.starting { ProgressView().frame(width: 44, height: 44) }
                    else { Image(systemName: "pip.enter").frame(width: 44, height: 44).contentShape(Rectangle()) }
                }
                .accessibilityLabel("Picture in Picture")
                .disabled(pip.starting || pip.presenting || player.isBuffering)
            }
            if !player.currentChapters.isEmpty {
                Spacer()
                Button { showChaptersPopover = true } label: {
                    Image(systemName: "list.bullet.rectangle").frame(width: 44, height: 44).contentShape(Rectangle())
                }.accessibilityLabel("Chapters")
            }
            Spacer()
            Button { showTracksPopover = true } label: {
                Image(systemName: "captions.bubble").frame(width: 44, height: 44).contentShape(Rectangle())
            }.accessibilityLabel("Audio and subtitles")
            Spacer()
            Button { showSettingsPopover = true } label: {
                Image(systemName: "slider.horizontal.3").frame(width: 44, height: 44).contentShape(Rectangle())
            }.accessibilityLabel("Playback settings")
        }.font(.title3).frame(maxWidth: 480)
    }

    #endif

    private func setSpeed(_ speed: Double) {
        guard mayChangeTransport else { return }
        player.setSpeed(speed)
        if appState.videoID == videoID, appState.canControlRoom {
            appState.engine.wtSetRate(rate: speed)
        }
        scheduleControlsHide()
    }

    private var trackKey: String { "\(item.serverId)::\(item.id)::\(session.versionId)" }

    private func rememberTracks(audioChanged: Bool = false) {
        guard appState.settings.rememberTracksPerTitle, appState.videoID == videoID,
              reporter.owner.profileID == (try? appState.engine.activeProfile().id) else { return }
        var preference = ScopedTrackPref(itemKey: trackKey,
            audioStreamId: player.selectedAudioId, subtitleStreamId: player.subtitleIDForPersistence,
            audioDelayMs: player.audioDelayMs, subtitleDelayMs: player.subtitleDelayMs)
        if !audioChanged { preference = preference.preservingAudio(from: player.preferredTracks) }
        player.preferredTracks = preference
        do { try appState.engine.saveScopedTrackPref(pref: preference) }
        catch { player.showToast(error.userFacingMessage) }
    }

    private func trackChoice(_ title: String, selected: Bool, audio: Bool = false, action: @escaping () -> Void) -> some View {
        Button {
            action()
            // mpv subtitle choices publish subtitlePreferenceChanged after confirmation.
            if audio { rememberTracks(audioChanged: true) }
        } label: {
            HStack {
                Text(title).multilineTextAlignment(.leading)
                Spacer()
                if selected { Image(systemName: "checkmark").foregroundStyle(Color.accentColor) }
            }.frame(minHeight: 44).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var nativeTracks: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Audio").font(.headline)
            if player.usesMpvBackend && !session.audioStreams.isEmpty {
                ForEach(Array(session.audioStreams.filter { !$0.isExternal }.enumerated()), id: \.element.id) { index, stream in
                    trackChoice(stream.displayTitle, selected: player.selectedAudioId == stream.id, audio: true) {
                        player.selectAudioStream(stream, ordinal: index)
                    }
                }
            } else if let group = player.avAudio { trackOptions(group, audio: true) }
            else { Text("Default audio").foregroundStyle(.secondary) }
            Divider()
            Text("Subtitles").font(.headline)
            if player.usesMpvBackend && !player.subtitleStreams.isEmpty {
                trackChoice("Off", selected: player.selectedSubtitleId == nil) {
                    player.selectSubtitleStream(nil, ordinal: nil)
                }
                ForEach(player.subtitleStreams.filter { !$0.isExternal || $0.externalUrl?.isEmpty == false }, id: \.id) { stream in
                    trackChoice(stream.displayTitle, selected: player.selectedSubtitleId == stream.id) {
                        player.selectSubtitleStream(stream, ordinal: nil)
                    }
                }
            } else if let selected = player.plexSubtitleID {
                Text(player.subtitleStreams.first { $0.id == selected }?.displayTitle ?? "Plex subtitles")
                Button("Reload Without Plex Subtitles") {
                    if player.reloadPlexSubtitles(nil) { rememberTracks() }
                }
            } else if let group = player.avSubtitles { trackOptions(group) }
            else if player.missingPlexSubtitles.isEmpty { Text("No embedded subtitles in this stream").foregroundStyle(.secondary) }
            if !session.isOffline && item.serverType == .plex {
                if !player.usesMpvBackend, session.hlsStreamUrl != nil {
                    ForEach(player.missingPlexSubtitles, id: \.id) { stream in
                        Button("Reload with " + stream.displayTitle) {
                            guard player.reloadPlexSubtitles(stream) else { return }
                            showTracksPopover = false
                        }
                    }
                }
                subtitleRefreshStatus
                Button("Search Online") {
                    clearSubtitleSearch()
                    showTracksPopover = false
                    showSubtitleSearchSheet = true
                }
            }
        }.frame(maxWidth: .infinity, alignment: .leading).padding()
    }

    @ViewBuilder private func trackOptions(_ group: AVMediaSelectionGroup, audio: Bool = false) -> some View {
        let selected = player.avPlayer.currentItem?.currentMediaSelection.selectedMediaOption(in: group)
        if !audio && group.allowsEmptySelection {
            Button {
                if player.selectAVTrack(nil, in: group) { rememberTracks() }
            } label: {
                HStack { Text("Off"); Spacer(); if selected == nil { Image(systemName: "checkmark") } }
                    .frame(minHeight: 44).contentShape(Rectangle())
            }
        }
        ForEach(group.options, id: \.self) { option in
            Button {
                if player.selectAVTrack(option, in: group) { rememberTracks(audioChanged: audio) }
            } label: {
                let name = audio && group.options.count == 1 && option.locale == nil ? "Default audio" : option.displayName
                HStack { Text(name); Spacer(); if selected == option { Image(systemName: "checkmark") } }
                    .frame(minHeight: 44).contentShape(Rectangle())
            }
        }
    }
    #if !os(iOS)
    private var topBar: some View {
        HStack(spacing: CinlumLayout.tv(14, 40)) {
            Button {
                player.stop()
                appState.closeVideoPlayer(video: videoID)
            } label: {
                Image(systemName: "chevron.left")
                    .font(.system(size: CinlumLayout.tv(16, 30), weight: .bold))
                    .frame(width: CinlumLayout.tv(36, 68), height: CinlumLayout.tv(36, 68))
                    #if !os(tvOS)
                    .background(Color(white: 0.12), in: RoundedRectangle(cornerRadius: 8))
                    #endif
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Close Player")

            VStack(alignment: .leading, spacing: 2) {
                Text(item.title)
                    .font(.system(size: CinlumLayout.tv(16, 30), weight: .bold))
                    .foregroundStyle(.white)
                if let sub = item.episodeContext ?? item.grandparentTitle ?? item.subtitle {
                    Text(sub)
                        .font(.system(size: CinlumLayout.tv(12, 23)))
                        .foregroundStyle(.white.opacity(0.75))
                }
            }

            Spacer()

            if let wt = appState.watchTogetherState, wt.isConnected {
                Label("Watch Together • \(wt.formattedCode)", systemImage: "person.2.fill")
                    .font(.system(size: CinlumLayout.tv(12, 23), weight: .semibold))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(.indigo.opacity(0.8), in: Capsule())
            }

            Button {
                showFileInfoSheet = true
            } label: {
                Image(systemName: "info.circle")
                    .font(.system(size: CinlumLayout.tv(16, 30)))
                    .frame(width: CinlumLayout.tv(34, 64), height: CinlumLayout.tv(34, 64))
                    #if !os(tvOS)
                    .background(Color(white: 0.12), in: RoundedRectangle(cornerRadius: 8))
                    #endif
            }
            .buttonStyle(.plain)
            .accessibilityLabel("File & Stream Info")
            .help("File & Stream Info")

            #if os(macOS)
            Button {
                PlatformWindow.toggleFullscreen()
            } label: {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
                    .font(.system(size: CinlumLayout.tv(14, 28)))
                    .frame(width: CinlumLayout.tv(34, 64), height: CinlumLayout.tv(34, 64))
                    #if !os(tvOS)
                    .background(Color(white: 0.12), in: RoundedRectangle(cornerRadius: 8))
                    #endif
            }
            .buttonStyle(.plain)
            .help("Toggle Fullscreen")
            #endif
        }
        #if !os(tvOS)
        .foregroundStyle(.white)
        #endif
        .padding(.horizontal, 24)
        .padding(.top, 12)
    }

    private var bottomBar: some View {
        VStack(spacing: 12) {
            // Scrub bar
            HStack(spacing: 12) {
                Text(formatDurationMs(player.currentTimeMs))
                    .font(.system(size: CinlumLayout.tv(12, 23), design: .monospaced))
                    .foregroundStyle(.white.opacity(0.85))
                    .frame(width: CinlumLayout.tv(60, 125), alignment: .trailing)

                CinlumSlider(
                    value: Binding(
                        get: { Double(player.currentTimeMs) },
                        set: { seekFromControls(to: Int64($0)) }
                    ),
                    range: 0...max(1, Double(player.durationMs))
                )
                .disabled(controlsDisabled)
                .tint(CinlumTheme.accent(from: appState.settings.accentHex))

                Text("-\(formatDurationMs(max(0, player.durationMs - player.currentTimeMs)))")
                    .font(.system(size: CinlumLayout.tv(12, 23), design: .monospaced))
                    .foregroundStyle(.white.opacity(0.85))
                    .frame(width: CinlumLayout.tv(66, 140), alignment: .leading)
            }

            HStack(spacing: 18) {
                volumeControls
                Spacer()
                transportControls
                Spacer()
                secondaryControls
            }
            #if !os(tvOS)
            .foregroundStyle(.white)
            #endif
        }
        .padding(.horizontal, CinlumLayout.inset)
        .padding(.bottom, 24)
    }

    private var volumeControls: some View {
        HStack(spacing: 6) {
            Button(action: player.toggleMute) {
                Image(systemName: player.isMuted || player.volume == 0 ? "speaker.slash.fill" : "speaker.wave.2.fill")
            }
            .buttonStyle(.plain)
            .accessibilityLabel(player.isMuted ? "Unmute" : "Mute")
            CinlumSlider(value: Binding(get: { player.volume }, set: { player.setVolume($0) }), range: 0...1)
                .frame(width: CinlumLayout.tv(84, 260))
                .tint(.white)
        }
    }

    #endif

    private var transportControls: some View {
        HStack(spacing: 18) {
            Button { seekFromControls(to: player.currentTimeMs - 10_000) } label: {
                Image(systemName: "gobackward.10").font(.system(size: CinlumLayout.tv(23, 36)))
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(controlsDisabled)
            .accessibilityLabel("Back 10 seconds")

            Button {
                togglePlayback()
            } label: {
                Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                    .font(.system(size: CinlumLayout.tv(24, 44)))
                    .frame(width: CinlumLayout.tv(48, 90), height: CinlumLayout.tv(48, 90))
                    .background(.white, in: Circle())
                    .foregroundStyle(.black)
            }
            .buttonStyle(.plain)
            .disabled(controlsDisabled && !player.sleepExpired)
            .accessibilityLabel(player.isPlaying ? "Pause" : "Play")

            Button { seekFromControls(to: player.currentTimeMs + 10_000) } label: {
                Image(systemName: "goforward.10").font(.system(size: CinlumLayout.tv(23, 36)))
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(controlsDisabled)
            .accessibilityLabel("Forward 10 seconds")

            if let next = session.nextItem {
                Button {
                    Task { await appState.advanceVideo(next, from: videoID) }
                } label: {
                    Image(systemName: "forward.end.fill").font(.system(size: CinlumLayout.tv(18, 34)))
                        .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!VideoAuthority(appState.watchTogetherState).permitsAdvance)
                .accessibilityLabel("Next episode")
                .accessibilityHint(next.title)
                .help("Next: \(next.title)")
            }
        }
    }

    #if !os(iOS)
    private var secondaryControls: some View {
        HStack(spacing: 4) {
            if !player.currentChapters.isEmpty {
                Button { showChaptersPopover.toggle() } label: {
                    Image(systemName: "list.bullet.rectangle")
                        .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Chapters")
                .cinlumPopoverOrSheet(isPresented: $showChaptersPopover) { chaptersPopover }
            }

            Button { showTracksPopover.toggle() } label: {
                Image(systemName: "captions.bubble")
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Audio and subtitles")
            .cinlumPopoverOrSheet(isPresented: $showTracksPopover) {
                ScrollView { nativeTracks }.cinlumSheetSize(width: CinlumLayout.tv(340, 900), height: CinlumLayout.tv(440, 740))
            }

            Button { showSettingsPopover.toggle() } label: {
                Image(systemName: "slider.horizontal.3")
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Playback Settings")
            .cinlumPopoverOrSheet(isPresented: $showSettingsPopover) { playbackSettingsPopover }
        }
        .font(.system(size: CinlumLayout.tv(16, 30)))
    }

    #endif

    private var chaptersPopover: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Chapters").font(.headline).padding(.bottom, 4)
            ScrollView {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(player.currentChapters, id: \.id) { ch in
                        Button {
                            seekFromControls(to: ch.startMs)
                            showChaptersPopover = false
                        } label: {
                            HStack {
                                Text(ch.title).lineLimit(1)
                                Spacer()
                                Text(formatDurationMs(ch.startMs))
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.vertical, 4)
                        }
                        .buttonStyle(.plain)
                        .disabled(controlsDisabled)
                    }
                }
            }
        }
        .padding()
        .frame(width: CinlumLayout.tv(280, 760), height: CinlumLayout.tv(320, 670))
    }

    private var playbackSettingsPopover: some View {
        VStack(alignment: .leading, spacing: 14) {
            #if os(iOS)
            Text("Playback").font(.title2.bold())
            Picker("Video fit", selection: $player.videoFit) {
                Text("Fit").tag(VideoFit.fit)
                Text("Fill").tag(VideoFit.fill)
                Text("Stretch").tag(VideoFit.stretch)
            }.pickerStyle(.segmented)
            HStack {
                Text("Zoom").font(.headline)
                Spacer()
                Text("\(Int((player.videoZoom * 100).rounded()))%").monospacedDigit()
                Button("Reset") {
                    player.setZoom(1, notify: false)
                    player.videoFit = .fit
                }
            }
            Slider(value: Binding(get: { player.videoZoom }, set: { player.setZoom($0, notify: false) }),
                   in: PlaybackDefaults.overlayZoomRange, step: 0.05).accessibilityLabel("Video zoom")
            Divider()
            LabeledContent("Speed") {
                Picker("Speed", selection: Binding(get: { player.playbackSpeed }, set: setSpeed)) {
                    ForEach([0.5, 0.75, 1, 1.25, 1.5, 1.75, 2.0], id: \.self) { value in
                        Text(String(format: "%g×", value)).tag(value)
                    }
                }.labelsHidden().disabled(controlsDisabled)
            }
            if player.usesMpvBackend {
                Stepper("Audio delay  \(player.audioDelayMs) ms", value: Binding(
                    get: { player.audioDelayMs }, set: { player.setAudioDelay(ms: $0); rememberTracks() }),
                    in: -5000...5000, step: 50)
                Stepper("Subtitle delay  \(player.subtitleDelayMs) ms", value: Binding(
                    get: { player.subtitleDelayMs }, set: { player.setSubtitleDelay(ms: $0); rememberTracks() }),
                    in: -10000...10000, step: 100)
            }
            LabeledContent("Sleep timer") {
                Menu {
                    Button("Off") { player.setSleepTimer(minutes: nil) }
                    ForEach([15, 30, 45, 60, 90], id: \.self) { minutes in
                        Button("\(minutes) minutes") { player.setSleepTimer(minutes: minutes) }
                    }
                    Button("End of video") { player.setSleepTimer(minutes: nil, endOfVideo: true) }
                } label: {
                    Text(player.sleepTimerMinutesRemaining.map { $0 == 0 ? "End of video" : "\($0) min" } ?? "Off")
                }
            }
            #else
            Text("Playback Controls").font(.headline)

            VStack(alignment: .leading, spacing: 4) {
                Text("Speed: \(String(format: "%gx", player.playbackSpeed))").font(.caption)
                HStack(spacing: 6) {
                    ForEach([0.5, 1.0, 1.25, 1.5, 2.0], id: \.self) { spd in
                        Button("\(String(format: "%g", spd))x") {
                            setSpeed(spd)
                        }
                        .buttonStyle(.bordered)
                        .disabled(controlsDisabled)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 4) {
                Text("Zoom: \(Int(player.videoZoom * 100))%").font(.caption)
                CinlumSlider(value: Binding(get: { player.videoZoom }, set: { player.setZoom($0) }),
                             range: PlaybackDefaults.overlayZoomRange)
            }

            #if os(macOS)
            VStack(alignment: .leading, spacing: 4) {
                Text("Audio Sync Offset: \(player.audioDelayMs) ms").font(.caption)
                CinlumStepper(
                    label: "",
                    value: Binding(get: { player.audioDelayMs }, set: { player.setAudioDelay(ms: $0) }),
                    range: -2000...2000,
                    step: 50
                )
            }

            #endif
            VStack(alignment: .leading, spacing: 4) {
                Text("Sleep Timer").font(.caption)
                HStack(spacing: 6) {
                    Button("Off") { player.setSleepTimer(minutes: nil) }
                    Button("15m") { player.setSleepTimer(minutes: 15) }
                    Button("30m") { player.setSleepTimer(minutes: 30) }
                    Button("60m") { player.setSleepTimer(minutes: 60) }
                    Button("End") { player.setSleepTimer(minutes: nil, endOfVideo: true) }
                }
                .buttonStyle(.bordered)
            }

            #endif
            BufferAheadPicker(target: $appState.settings.cacheAhead)
                .onChange(of: appState.settings.cacheAhead) { _, _ in appState.saveSettings() }
            #if os(macOS) || os(iOS)
            Divider()
            Picker("libmpv Shader Preset", selection: $appState.settings.shaderPreset) {
                Text("None").tag("none")
                Text("Anime4K Fast").tag("anime4k_fast")
                Text("Anime4K HQ").tag("anime4k_hq")
                if VideoPlayerEngine.computeShaders {
                    Text("ArtCNN").tag("artcnn")
                    Text("NVScaler").tag("nvscaler")
                }
            }
            .disabled(!player.usesMpvBackend)
            .onChange(of: appState.settings.shaderPreset) { _, _ in appState.saveSettings() }
            #endif
        }
        .padding()
        .cinlumSheetSize(width: CinlumLayout.tv(310, 820))
    }

    private func clearSubtitleSearch() {
        subtitleRequest = UUID()
        subtitleResults = []
        subtitleMessage = nil
    }

    @ViewBuilder
    private var subtitleRefreshStatus: some View {
        if subtitleDownloads.busy {
            ProgressView("Updating subtitles…")
        } else {
            if let message = subtitleDownloads.message { Text(message).font(.subheadline) }
            if let key = subtitleDownloads.pendingKeys.first {
                Button("Retry Refresh") { downloadSubtitle(key) }
            }
        }
    }

    private func downloadSubtitle(_ key: String) {
        Task {
            let refresh = await subtitleDownloads.fetch(key, item: item, edition: session.versionId,
                existing: player.subtitleStreams, engine: appState.engine) { appState.videoID == videoID && !Task.isCancelled }
            guard appState.videoID == videoID, let refresh else { return }
            player.refreshSubtitles(refresh.streams)
            guard refresh.hasNewTracks else { return }
            if let message = subtitleDownloads.message { player.showToast(message) }
            showSubtitleSearchSheet = false
        }
    }

    private var onlineSubtitleSheet: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Online Subtitle Search").font(.title3.bold())
            CinlumSearchBar(
                placeholder: "Title or release name...",
                text: $subtitleQuery,
                onSubmit: {
                    clearSubtitleSearch()
                    let request = subtitleRequest
                    let query = subtitleQuery
                    subtitleMessage = "Searching…"
                    Task {
                        do {
                            let results = try await appState.engine.searchOnlineSubtitles(
                                serverId: item.serverId, itemId: item.id, language: "eng",
                                query: query.isEmpty ? nil : query
                            )
                            guard request == subtitleRequest, showSubtitleSearchSheet else { return }
                            subtitleResults = results
                            subtitleMessage = results.isEmpty ? "No subtitles found." : nil
                        } catch {
                            guard request == subtitleRequest, showSubtitleSearchSheet else { return }
                            subtitleMessage = "Subtitle search failed. Check your server’s subtitle providers."
                        }
                    }
                },
                onClear: clearSubtitleSearch
            )
            .onChange(of: subtitleQuery) { _, _ in clearSubtitleSearch() }
            if let subtitleMessage { Text(subtitleMessage).font(.subheadline) }
            subtitleRefreshStatus
            List(subtitleResults, id: \.id) { sub in
                HStack {
                    VStack(alignment: .leading) {
                        Text(sub.title).fontWeight(.medium)
                        Text("\(sub.language) • \(sub.codec.uppercased()) • Score \(sub.score)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button(subtitleDownloads.pendingKeys.contains(sub.downloadKey) ? "Retry Refresh" : "Download") {
                        downloadSubtitle(sub.downloadKey)
                    }
                    .disabled(subtitleDownloads.busy)
                }
            }
            HStack {
                Spacer()
                Button("Close") { showSubtitleSearchSheet = false }
            }
        }
        .padding()
        .cinlumSheetSize(width: CinlumLayout.tv(480, 1100), height: CinlumLayout.tv(380, 740))
    }

    private func seekFromControls(to ms: Int64) {
        guard mayChangeTransport else { return }
        player.seek(toMs: ms)
        broadcastSeek()
        scheduleControlsHide()
    }

    private func broadcastSeek() {
        if appState.videoID == videoID, appState.canControlRoom {
            appState.engine.wtSeek(positionMs: player.currentTimeMs)
        }
    }

    private func togglePlayback() {
        guard appState.videoID == videoID else { return }
        let transport = appState.transport(in: appState.engine.wtState())
        if player.sleepExpired {
            player.resumeAfterSleep()
            // Explicit Play rejoins the current room on its next update. Even a
            // controller must not change anyone else's transport on wake.
            if transport != .local { return }
        }
        guard transport.permitsChanges else { return }
        player.togglePlayPause()
        guard appState.videoID == videoID, appState.canControlRoom else { return }
        if player.isPlaying {
            appState.engine.wtPlay()
        } else {
            appState.engine.wtPause(positionMs: player.currentTimeMs)
        }
    }

    private func toggleControls() {
        withAnimation(.easeInOut(duration: 0.2)) { showControls.toggle() }
        if showControls { scheduleControlsHide() }
    }

    private func scheduleControlsHide() {
        hideTask?.cancel()
        hideTask = Task {
            try? await Task.sleep(nanoseconds: 3_500_000_000)
            if !Task.isCancelled && player.isPlaying && !player.isBuffering && scrubbingMs == nil &&
                !showTracksPopover && !showSettingsPopover && !showChaptersPopover && !showFileInfoSheet && !showSubtitleSearchSheet {
                withAnimation(.easeOut(duration: 0.25)) { showControls = false }
            }
        }
    }
}

struct FileInfoSheetView: View {
    let item: MediaItem
    let detail: MediaDetail?
    let session: PlaybackSessionInfo
    let backend: String
    let usingHLS: Bool
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("File & Stream Information").font(.title3.bold())
                Spacer()
                Button("Done") { dismiss() }
            }
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    LabeledContent("Title", value: item.title)
                    LabeledContent("Server", value: "\(item.serverName) (\(String(describing: item.serverType)))")
                    LabeledContent("Playback Mode", value: session.isOffline ? "Offline" : (usingHLS ? "HLS" : (session.isDirectPlay ? "Direct Play" : "Transcode")))
                    LabeledContent("Player Backend", value: backend)

                    if let versions = detail?.versions {
                        ForEach(versions, id: \.id) { v in
                            CinlumCardBox(title: "Version: \(v.title)") {
                                VStack(alignment: .leading, spacing: 4) {
                                    if let path = v.filePath { LabeledContent("File", value: path) }
                                    if let c = v.container { LabeledContent("Container", value: c.uppercased()) }
                                    if let sz = v.sizeBytes { LabeledContent("Size", value: formatBytes(sz)) }
                                    if let br = v.bitrate {
                                        let kbps = item.serverType == .plex ? br : br / 1_000
                                        LabeledContent("Bitrate", value: "\(kbps) kbps")
                                    }
                                    Divider()
                                    ForEach(v.streams, id: \.id) { s in
                                        Text("• [\(String(describing: s.kind))] \(s.displayTitle) (\(s.codec))")
                                            .font(.caption)
                                    }
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(6)
                            }
                        }
                    }
                }
            }
        }
        .padding()
        .cinlumSheetSize(width: CinlumLayout.tv(560, 1200), height: CinlumLayout.tv(460, 780))
    }
}
