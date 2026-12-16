import AVFoundation
import Combine
import Foundation
import MediaPlayer
import SwiftUI

/// Native macOS gapless music player with full queue management, synced lyrics,
/// persistent mini-player state, sleep timer, and macOS Control Center / Media Key integration.
@MainActor
final class MusicPlayerEngine: ObservableObject {
    private struct QueueEntry {
        let track: MediaItem
        let versionID: String?
    }
    @Published private var entries = [QueueEntry]()
    var queue: [MediaItem] {
        get { entries.map(\.track) }
        set { entries = newValue.map { QueueEntry(track: $0, versionID: nil) } }
    }
    @Published var currentIndex: Int = 0
    @Published var isPlaying = false
    @Published var currentTimeMs: Int64 = 0
    @Published var durationMs: Int64 = 0
    @Published var volume: Double = 0.85
    @Published var isShuffled = false
    @Published var repeatMode: RepeatMode = .off
    enum LyricsState: Equatable {
        case idle, loading, failed
        case loaded([LyricsLine])
    }

    @Published private(set) var lyrics: LyricsState = .idle
    private(set) var lyricsTask: Task<Void, Never>?
    @Published var showNowPlayingSheet = false
    @Published var playbackError: String? {
        didSet {
            // The iOS audio binding and AVPlayer's item observer both report
            // terminal errors here, after checking their current load.
            if playbackError != nil && !videoOwnsTransport { publishNowPlaying(nil) }
        }
    }

    enum RepeatMode: String, CaseIterable {
        case off = "Off"
        case all = "All"
        case one = "One"
    }

    var currentTrack: MediaItem? {
        guard entries.indices.contains(currentIndex) else { return nil }
        return entries[currentIndex].track
    }

    private var engine: CinlumEngine?
    var profileID: String?
    private var loadID = UUID()
    private var preparingTrack = false
    private var pendingSeekMs: Int64?
    private var preparingScene: UUID?
    var acceptsScene: (UUID) -> Bool = { _ in true }

    func disconnectScene(_ scene: UUID) {
        guard preparingScene == scene else { return }
        retireTrack(preservingSeek: true)
        resumeRequiresLoad = currentTrack != nil
    }
    private var resumeRequiresLoad = false
    private var videoOwnsTransport = false
    // Collections, direct rows and queue controls can originate in another window.
    var willPlay: (() -> Void)?

    private let publishNowPlaying: ([String: Any]?) -> Void

    init(publishNowPlaying: @escaping ([String: Any]?) -> Void = {
        MPNowPlayingInfoCenter.default().nowPlayingInfo = $0
    }) {
        self.publishNowPlaying = publishNowPlaying
    }

    func yieldToVideo() {
        videoOwnsTransport = true
        publishNowPlaying(nil)
        mixID = UUID()
        if preparingTrack {
            retireTrack(preservingSeek: true)
            resumeRequiresLoad = currentTrack != nil
        } else if isPlaying {
            togglePlayPause()
        }
    }

    func releaseVideoTransport() {
        guard videoOwnsTransport else { return }
        videoOwnsTransport = false
        updateNowPlayingInfo()
    }

    private var mixID = UUID()
    private(set) var offlineSession: PlaybackSessionInfo?
    #if os(iOS)
    private let audio = VideoPlayerEngine()
    private var audioErrorBinding: AnyCancellable?
    #else
    private let player = AVPlayer()
    private var installed: (item: AVPlayerItem, reporter: PlaybackReporter)?
    private var timeObserver: Any?
    private var statusObserver: NSKeyValueObservation?
    private var playbackObserver: NSKeyValueObservation?
    private var reachedEnd = false
    private var lastReportedMs: Int64 = -1

    #endif

    func updateSettings(_ settings: AppSettings, replacing old: AppSettings) {
        #if os(iOS)
        if audio.audioOnly { audio.updateSettings(settings, replacing: old) }
        #else
        guard let item = installed?.item, (item.asset as? AVURLAsset)?.url.isFileURL == false else { return }
        if old.cacheAhead != settings.cacheAhead {
            item.preferredForwardBufferDuration = Double(cacheAheadSeconds(target: settings.cacheAhead) ?? 0)
        }
        if old.audioQuality != settings.audioQuality {
            item.preferredPeakBitRate = settings.audioQuality.preferredBitRate
        }
        #endif
    }

    func configure(engine: CinlumEngine) {
        self.engine = engine
        #if os(iOS) || os(tvOS)
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default)
        try? AVAudioSession.sharedInstance().setActive(true)
        #endif
        setupRemoteCommands()
        #if os(iOS)
        audio.$currentTimeMs.assign(to: &$currentTimeMs)
        audio.$durationMs.assign(to: &$durationMs)
        audio.$isPlaying.assign(to: &$isPlaying)
        // Assigning to the projected publisher would bypass playbackError's
        // didSet and leave stale Now Playing metadata after a decoder error.
        audioErrorBinding = audio.$playbackError.sink { [weak self] error in
            self?.playbackError = error
        }
        #else
        setupTimeObserver()
        #endif
    }

    func playTracks(_ tracks: [MediaItem], startIndex: Int = 0, versionID: String? = nil,
                    offline: PlaybackSessionInfo? = nil,
                    resume: PlaybackReporter.ResumeRead? = nil, scene: UUID? = nil) async {
        guard !tracks.isEmpty, scene.map(acceptsScene) ?? true else { return }
        willPlay?()
        offlineSession = offline
        let index = max(0, min(startIndex, tracks.count - 1))
        entries = tracks.enumerated().map { row, track in
            QueueEntry(track: track, versionID: row == index && offline == nil ? versionID : nil)
        }
        currentIndex = index
        retireTrack()
        await loadCurrentTrack(offlineResume: resume, scene: scene)
    }

    func selectQueueEntry(_ index: Int) {
        guard entries.indices.contains(index) else { return }
        let sameEntry = index == currentIndex
        // Reselect and Repeat All replay the same file from the beginning.
        // A failed load uses retry() instead and retains its requested offset.
        if sameEntry { offlineSession?.resumePositionMs = 0 }
        currentIndex = index
        scheduleLoad(sameEntry ? .replay : .newEntry)
    }

    func playNext(_ track: MediaItem) {
        if entries.isEmpty {
            addToQueue(track)
        } else {
            entries.insert(QueueEntry(track: track, versionID: nil), at: min(currentIndex + 1, entries.count))
        }
    }

    func addToQueue(_ track: MediaItem) {
        if entries.isEmpty {
            queue = [track]
            currentIndex = 0
            scheduleLoad()
        } else {
            entries.append(QueueEntry(track: track, versionID: nil))
        }
    }

    func removeFromQueue(at offsets: IndexSet) {
        let removedCurrent = offsets.contains(currentIndex)
        currentIndex -= offsets.count(in: 0..<currentIndex)
        entries.remove(atOffsets: offsets)
        if entries.isEmpty {
            stop()
        } else if currentIndex >= entries.count {
            // Keep the sheet anchored to a remaining row, paused until Play.
            retireTrack()
            currentIndex = entries.count - 1
            offlineSession = nil
            playbackError = nil
            resumeRequiresLoad = true
        } else if removedCurrent {
            scheduleLoad()
        }
    }

    func moveInQueue(from source: IndexSet, to destination: Int) {
        // Use the original row index as identity, including duplicate tracks.
        var order = Array(entries.indices)
        order.move(fromOffsets: source, toOffset: destination)
        guard let index = order.firstIndex(of: currentIndex) else { return }
        currentIndex = index
        entries = order.map { entries[$0] }
    }

    func playCollection(_ children: [MediaItem], scene: UUID?, isCurrent: () -> Bool) async throws {
        guard let engine else { return }
        let request = UUID()
        mixID = request
        var tracks = [MediaItem]()
        for child in children {
            if child.mediaType == .track { tracks.append(child) }
            if child.mediaType == .album {
                let detail = try await engine.getMediaDetail(serverId: child.serverId, itemId: child.id)
                guard mixID == request, isCurrent(), !Task.isCancelled else { return }
                tracks += detail.children.filter { $0.mediaType == .track }
            }
        }
        guard mixID == request, isCurrent(), !Task.isCancelled else { return }
        guard !tracks.isEmpty else { throw CinlumError.NotFound(message: "No tracks found.") }
        await playTracks(tracks, scene: scene)
    }

    func startInstantMix(for item: MediaItem, scene: UUID?, isCurrent: @escaping () -> Bool) -> Task<Void, Never>? {
        guard let engine else { return nil }
        let request = UUID()
        mixID = request
        return Task {
            guard mixID == request, isCurrent(),
                  let mix = try? await engine.getInstantMix(serverId: item.serverId, itemId: item.id),
                  mixID == request, isCurrent(), !mix.isEmpty else { return }
            await playTracks(mix, scene: scene)
        }
    }

    func retry() { scheduleLoad(.retry) }

    private enum LoadReason { case newEntry, replay, retry }

    private func scheduleLoad(_ reason: LoadReason = .newEntry) {
        guard currentTrack != nil else { return }
        willPlay?()
        if reason == .newEntry { offlineSession = nil }
        retireTrack(preservingSeek: reason == .retry)
        preparingTrack = true
        let request = loadID
        Task {
            guard request == loadID else { return }
            await loadCurrentTrack(replay: reason == .replay)
        }
    }

    private func loadCurrentTrack(replay: Bool = false, offlineResume: PlaybackReporter.ResumeRead? = nil, scene: UUID? = nil) async {
        let requestID = loadID
        preparingTrack = true
        preparingScene = scene
        defer {
            if requestID == loadID {
                preparingTrack = false
                preparingScene = nil
            }
        }
        guard let engine, let track = currentTrack, let owner = profileID, (try? engine.activeProfile().id) == owner else { return }
        durationMs = track.durationMs
        loadLyrics()
        playbackError = nil
        do {
            var session: PlaybackSessionInfo
            if let offlineSession {
                session = offlineSession
                // Retiring the previous track above may have queued its final
                // position. Only a fresh Downloads launch carries this read.
                if let offlineResume {
                    offlineResume.apply(to: &session, profile: owner, server: track.serverId, item: track.id)
                    self.offlineSession = session
                }
            } else {
                let resume = PlaybackReporter.beginResumeRead()
                session = try await engine.startPlaybackSession(
                    serverId: track.serverId, itemId: track.id, versionId: entries[currentIndex].versionID, quality: .original)
                resume.apply(to: &session, profile: owner, server: track.serverId, item: track.id)
            }
            guard requestID == loadID, !Task.isCancelled, (try? engine.activeProfile().id) == owner else { return }
            // The resume threshold applies only to saved progress, never to an explicit scrub.
            let start = pendingSeekMs ?? (!replay && session.resumePositionMs > 3000 ? session.resumePositionMs : 0)
            currentTimeMs = start
            let reporter = PlaybackReporter(owner: PlaybackOwner(profileID: owner, serverID: track.serverId,
                itemID: track.id, provider: session.progressOwner), engine: engine)
            let preferences = try engine.getSettings()
            session.streamUrl = preferences.audioQuality.musicURL(session.streamUrl, provider: track.serverType,
                offline: session.isOffline)
            #if os(iOS)
            var settings = preferences
            settings.playbackDefaults.speed = 1
            settings.playbackDefaults.volume = volume
            audio.load(session: session, settings: settings, audioOnly: true, durationMs: track.durationMs,
                initialPositionMs: start, onProgress: reporter.report, onEnded: { [weak self] in
                    guard let self, self.loadID == requestID, !self.videoOwnsTransport else { return }
                    self.nextTrack()
                })
            updateNowPlayingInfo()
            #else
            guard let url = URL(string: session.streamUrl) else { throw URLError(.badURL) }
            var opts: [String: Any] = [:]
            if !session.headers.isEmpty {
                opts["AVURLAssetHTTPHeaderFieldsKey"] = Dictionary(
                    uniqueKeysWithValues: session.headers.map { ($0.key, $0.value) }
                )
            }
            let item = AVPlayerItem(asset: AVURLAsset(url: url, options: opts))
            if !session.isOffline {
                if let seconds = cacheAheadSeconds(target: preferences.cacheAhead) {
                    item.preferredForwardBufferDuration = Double(seconds)
                }
                item.preferredPeakBitRate = preferences.audioQuality.preferredBitRate
            }
            statusObserver = item.observe(\.status, options: [.initial, .new]) { [weak self] playerItem, _ in
                Task { @MainActor in
                    guard let self, self.loadID == requestID, self.installed?.item === playerItem else { return }
                    if playerItem.status == .failed {
                        self.isPlaying = false
                        self.playbackError = playerItem.error?.localizedDescription ?? "Audio playback failed."
                    }
                }
            }
            installed = (item, reporter)
            player.replaceCurrentItem(with: item)
            player.volume = Float(volume)
            if start > 0 {
                await player.seek(to: CMTime(value: start, timescale: 1000))
                guard requestID == loadID, player.currentItem === item, !Task.isCancelled else { return }
            }
            playbackObserver = player.observe(\.timeControlStatus, options: [.new]) { [weak self] _, _ in
                Task { @MainActor in
                    guard let self, self.loadID == requestID, self.player.currentItem === item,
                          self.player.timeControlStatus == .playing else { return }
                    self.reachedEnd = false
                    reporter.report(self.currentTimeMs, self.durationMs, "started")
                    self.sample()
                }
            }
            guard item.status != .failed, playbackError == nil else { return }
            player.play()
            isPlaying = true
            updateNowPlayingInfo()
            #endif
            // A failed preparation can retry the same scrub, including an explicit zero.
            pendingSeekMs = nil
        } catch {
            guard requestID == loadID, !Task.isCancelled else { return }
            isPlaying = false
            playbackError = error.userFacingMessage
        }
    }

    func loadLyrics() {
        guard let engine, let track = currentTrack, let owner = profileID,
              (try? engine.activeProfile().id) == owner, lyrics != .loading else { return }
        let request = loadID
        lyrics = .loading
        lyricsTask = Task { [weak self] in
            guard !Task.isCancelled else { return }
            let result: LyricsState
            do {
                result = .loaded(try await engine.getTrackLyrics(serverId: track.serverId, itemId: track.id))
            } catch {
                result = .failed
            }
            guard let self, self.loadID == request, !Task.isCancelled else { return }
            self.lyrics = result
        }
    }

    func receiveRemote(_ command: String) {
        guard currentTrack != nil, playbackError == nil || command == "play" else { return }
        switch CompanionAction.resolve(command, playing: isPlaying, position: currentTimeMs, duration: durationMs) {
        case .toggle: togglePlayPause()
        case .seek(let target): seek(toMs: target)
        case nil: break
        }
    }

    func togglePlayPause() {
        guard currentTrack != nil else { return }
        if !isPlaying && (resumeRequiresLoad || playbackError != nil) { retry(); return }
        #if !os(iOS)
        guard installed != nil else { return }
        #endif
        if !isPlaying { willPlay?() }
        #if os(iOS)
        audio.togglePlayPause()
        updateNowPlayingInfo()
        #else
        if isPlaying {
            player.pause()
            isPlaying = false
        } else {
            player.play()
            isPlaying = true
        }
        updateNowPlayingInfo()
        sample(state: isPlaying ? "playing" : "paused")
        #endif
    }

    func nextTrack() {
        guard !entries.isEmpty else { return }
        if repeatMode == .one {
            if resumeRequiresLoad || playbackError != nil { retry(); return }
            willPlay?()
            offlineSession?.resumePositionMs = 0
            seek(toMs: 0)
            #if os(iOS)
            if !audio.isPlaying { audio.togglePlayPause() }
            #else
            guard installed != nil else { return }
            player.play()
            isPlaying = true
            #endif
            updateNowPlayingInfo()
            return
        }
        if currentIndex + 1 < entries.count {
            selectQueueEntry(currentIndex + 1)
        } else if repeatMode == .all {
            selectQueueEntry(0)
        } else {
            if isPlaying { togglePlayPause() }
            updateNowPlayingInfo()
        }
    }

    func previousTrack() {
        if currentTimeMs > 3000 {
            seek(toMs: 0)
            return
        }
        if currentIndex > 0 {
            selectQueueEntry(currentIndex - 1)
        }
    }

    func seek(toMs ms: Int64) {
        let target = max(0, durationMs > 0 ? min(ms, durationMs) : ms)
        #if os(iOS)
        let awaitingSession = preparingTrack
        #else
        let awaitingSession = preparingTrack && installed == nil
        #endif
        if awaitingSession || playbackError != nil || resumeRequiresLoad {
            pendingSeekMs = target
            currentTimeMs = target
            return
        }
        #if os(iOS)
        audio.seek(toMs: target)
        #else
        player.seek(to: CMTime(value: target, timescale: 1000))
        currentTimeMs = target
        #endif
        updateNowPlayingInfo()
    }

    func setVolume(_ vol: Double) {
        volume = max(0, min(1, vol))
        #if os(iOS)
        audio.setVolume(volume)
        #else
        player.volume = Float(volume)
        #endif
    }

    private func retireTrack(preservingSeek: Bool = false) {
        loadID = UUID()
        lyricsTask?.cancel()
        lyricsTask = nil
        lyrics = .idle
        if !preservingSeek { pendingSeekMs = nil }
        preparingTrack = false
        preparingScene = nil
        resumeRequiresLoad = false
        mixID = UUID()
        #if os(iOS)
        audio.stop()
        #else
        sample(state: "stopped")
        installed = nil
        playbackObserver?.invalidate()
        playbackObserver = nil
        reachedEnd = false
        statusObserver?.invalidate()
        statusObserver = nil
        player.pause()
        player.replaceCurrentItem(with: nil)
        lastReportedMs = -1
        #endif
        isPlaying = false
        currentTimeMs = pendingSeekMs ?? 0
        durationMs = 0
        if !videoOwnsTransport { publishNowPlaying(nil) }
    }

    func stop() {
        retireTrack()
        offlineSession = nil
        queue = []
        currentIndex = 0
        playbackError = nil
        showNowPlayingSheet = false
    }

    #if !os(iOS)
    private func sample(state: String? = nil) {
        guard let installed, installed.item === player.currentItem, installed.reporter.hasStarted, !reachedEnd else { return }
        let time = installed.item.currentTime()
        if time.isNumeric { currentTimeMs = max(0, time.convertScale(1000, method: .default).value) }
        let duration = installed.item.duration
        if duration.isNumeric { durationMs = max(0, duration.convertScale(1000, method: .default).value) }
        guard state != nil || durationMs > 0, state != nil || lastReportedMs < 0 || abs(currentTimeMs - lastReportedMs) >= 15_000 else { return }
        lastReportedMs = currentTimeMs
        installed.reporter.report(currentTimeMs, durationMs, state ?? (isPlaying ? "playing" : "paused"))
    }

    private func setupTimeObserver() {
        timeObserver = player.addPeriodicTimeObserver(
            forInterval: CMTime(seconds: 0.5, preferredTimescale: 600),
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.sample() }
        }
        NotificationCenter.default.addObserver(
            forName: AVPlayerItem.didPlayToEndTimeNotification,
            object: nil,
            queue: .main
        ) { [weak self] notif in
            Task { @MainActor in
                guard let self, !self.videoOwnsTransport, let finished = notif.object as? AVPlayerItem, finished == self.player.currentItem else { return }
                self.sample(state: "stopped")
                self.reachedEnd = true
                self.nextTrack()
            }
        }
    }

    #endif

    private func setupRemoteCommands() {
        let center = MPRemoteCommandCenter.shared()
        center.playCommand.addTarget { [weak self] _ in
            Task { @MainActor in if self?.videoOwnsTransport == false, self?.isPlaying == false { self?.togglePlayPause() } }
            return .success
        }
        center.pauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in if self?.videoOwnsTransport == false, self?.isPlaying == true { self?.togglePlayPause() } }
            return .success
        }
        center.togglePlayPauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in if self?.videoOwnsTransport == false { self?.togglePlayPause() } }
            return .success
        }
        center.nextTrackCommand.addTarget { [weak self] _ in
            Task { @MainActor in if self?.videoOwnsTransport == false { self?.nextTrack() } }
            return .success
        }
        center.previousTrackCommand.addTarget { [weak self] _ in
            Task { @MainActor in if self?.videoOwnsTransport == false { self?.previousTrack() } }
            return .success
        }
    }

    private func updateNowPlayingInfo() {
        guard !videoOwnsTransport, let track = currentTrack, playbackError == nil else { return }
        let info: [String: Any] = [
            MPMediaItemPropertyTitle: track.title,
            MPMediaItemPropertyArtist: track.grandparentTitle ?? track.subtitle ?? "",
            MPMediaItemPropertyAlbumTitle: track.parentTitle ?? "",
            MPMediaItemPropertyPlaybackDuration: Double(durationMs) / 1000.0,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: Double(currentTimeMs) / 1000.0,
            MPNowPlayingInfoPropertyPlaybackRate: isPlaying ? 1.0 : 0.0
        ]
        publishNowPlaying(info)
    }
}
