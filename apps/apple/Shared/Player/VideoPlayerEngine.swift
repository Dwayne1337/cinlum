import AVFoundation
import AVKit
import CryptoKit
#if os(macOS)
import AppKit
#else
import UIKit
#endif
import Combine
import Foundation
import SwiftUI

/// Unified native Apple video player engine:
/// - On macOS with `libmpv` available: plays ALL containers & codecs natively (MKV, HEVC, AV1,
///   VP9, DTS, TrueHD, AC3/EAC3, ASS/SSA/PGS subtitles, shaders) via `MpvBackend` OpenGL renderer.
/// - On iOS, AVKit supports Picture in Picture. Direct playback can fall back to libmpv with Metal.
/// - On tvOS, iOS compatibility streams, or macOS without `libmpv`: uses `AVPlayer` with automatic HLS Direct Stream
///   selection when the container or codec requires server conversion.
@MainActor
final class VideoPlayerEngine: ObservableObject {
    @Published var isPlaying = false
    @Published var isBuffering = true
    @Published private var opened = false
    var roomPhase: RoomPlayerPhase {
        RoomPlayerPhase(opened: opened, buffering: isBuffering, failed: playbackError != nil)
    }
    @Published var currentTimeMs: Int64 = 0
    @Published var durationMs: Int64 = 0
    @Published var volume: Double = 1.0
    @Published var isMuted = false
    @Published var playbackSpeed: Double = 1.0
    // Keep the user's framing intact while the decoder switches to a thumbnail.
    private var fittingThumbnail = false
    #if os(iOS)
    func setThumbnail(_ active: Bool) {
        fittingThumbnail = active
        guard usesMpvBackend else { return }
        mpvBackend.fit(active ? .fit : videoFit)
        mpvBackend.setDouble("video-zoom", active ? 0 : log2(videoZoom))
    }
    #endif

    @Published var videoZoom: Double = 1.0
    @Published var videoFit: VideoFit = .fit {
        didSet {
            #if os(iOS)
            if usesMpvBackend { mpvBackend.fit(fittingThumbnail ? .fit : videoFit) }
            #endif
        }
    }
    @Published var audioDelayMs: Int32 = 0
    @Published var subtitleDelayMs: Int32 = 0
    @Published var selectedAudioId: String?
    @Published var selectedSubtitleId: String?
    @Published var activeMarker: MediaMarker?
    @Published var autoSkipCountdown: Int?
    @Published private var sleep = PlaybackSleepTimer()
    var sleepTimerMinutesRemaining: Int? { sleep.minutes }
    var sleepExpired: Bool { sleep.expired }

    func resumeAfterSleep() { sleep.expired = false }
    @Published var osdToast: String?
    @Published var playbackError: String?
    @Published var backendName: String = "AVFoundation"
    @Published var usesMpvBackend = false

    let avPlayer = AVPlayer()
    #if os(macOS)
    let mpvBackend = MpvBackend()
    #elseif os(iOS)
    let mpvBackend = MobileMpv()
    @Published private(set) var audioOnly = false
    private var expectsVideo = false
    var automaticPiP = false
    private var canRetryWithMpv = false
    private var inlineSession: PlaybackSessionInfo?
    private var protectedStream = false
    #endif

    private var avTimeObserver: Any?
    private var avPlaybackObserver: NSKeyValueObservation?
    private var avNotifications: Set<AnyCancellable> = []
    private var preparationTask: Task<Void, Never>?
    private var retryPlexStart = false
    private var stallTask: Task<Void, Never>?
    private var avSession: PlaybackSessionInfo?
    private var avRoute = AVPlaybackRoute()
    private var pendingSeekMs: Int64?
    private var initialSeekPending: Bool { pendingSeekMs != nil }
    private var avTransport: AVTransportIntent {
        AVTransportIntent(opened: opened, ready: avPlayer.currentItem?.status == .readyToPlay,
                          seeking: initialSeekPending, playing: isPlaying, speed: playbackSpeed)
    }
    private var roomStart: PendingRoomStart?
    @Published private(set) var avAudio: AVMediaSelectionGroup?
    @Published private(set) var avSubtitles: AVMediaSelectionGroup?
    @Published private(set) var usingHLS = false
    var preferredTracks: ScopedTrackPref?
    // A temporary burn-in stream may omit the chosen audio. Keep the explicit
    // choice until this video ends, independently of the current item's default.
    private var sessionAudioID: String?
    private var avAudioIDs: [String?] = []
    private var avSubtitleIDs: [String?] = []
    private var avStatusObserver: NSKeyValueObservation?
    #if os(iOS)
    private var mpvStall = MpvStallMonitor()
    #endif
    private var mpvPollTimer: Timer?
    private var sleepTimer: Timer?
    private var markers: [MediaMarker] = []
    private var serverMarkers: [MediaMarker] = []
    @Published private(set) var currentChapters: [Chapter] = []
    private var episodePlayback = false
    private var markerRuntime = MarkerRuntime()
    private var embeddedChapters = [Chapter]()
    private var chapterChecks = 0
    private var observedMarker: MediaMarker?
    private var dismissedMarkers = Set<MediaMarker>()
    private var markerEnteredAt: Date?
    private var audioStreams: [MediaStream] = []
    @Published private(set) var subtitleStreams: [MediaStream] = []
    @Published private var subtitleChoice = AVSubtitleChoice.automatic
    let subtitlePreferenceChanged = PassthroughSubject<Void, Never>()
    var plexSubtitleID: String? { subtitleChoice.plexID }
    var subtitleIDForPersistence: String? {
        subtitleChoice.persistedID(selected: selectedSubtitleId, previous: preferredTracks?.subtitleStreamId)
    }
    private var lastReportedMs: Int64 = -1
    private var hasStarted = false

    private var onActivity: PlaybackReporter.ActivityHandler?
    private var confirmedActivity = PlaybackReporter.Activity.stopped

    private func confirmActivity(_ activity: PlaybackReporter.Activity) {
        guard confirmedActivity != activity, activity == .stopped || endState == .active else { return }
        confirmedActivity = activity
        var position = currentTimeMs
        if activity == .playing, !usesMpvBackend, let time = avPlayer.currentItem?.currentTime(), time.isNumeric {
            position = max(0, time.convertScale(1000, method: .default).value)
        }
        onActivity?(activity, position, durationMs)
    }

    private func playbackStarted() {
        confirmActivity(.playing)
        guard !hasStarted, endState == .active else { return }
        hasStarted = true
        onProgressReport?(currentTimeMs, durationMs, "started")
    }

    private func playbackEnded() {
        guard endState == .active else { return }
        endState = .ended
        confirmActivity(.stopped)
        hasStarted = false
        lastReportedMs = -1
        isPlaying = false
        if durationMs > 0 { currentTimeMs = durationMs }
        onProgressReport?(currentTimeMs, durationMs, "stopped")
        if sleep.expireAtEnd() {
            showToast("Sleep Timer: Playback Stopped")
        } else {
            onEnded?()
        }
    }

    private var endState = PlaybackEndState.active
    private var currentSettings: AppSettings?
    private var onProgressReport: ((Int64, Int64, String) -> Void)?
    private var onEnded: (() -> Void)?
    private var permitsAutoSkip: (() -> Bool)?
    private var onAutoSkip: ((Int64) -> Void)?

    static var computeShaders: Bool {
        #if os(iOS)
        return true
        #else
        return false
        #endif
    }

    private static let avNativeContainers: Set<String> = [
        "mp4", "mov", "m4v", "m3u8", "hls", "mp3", "aac", "flac", "alac", "wav", "m4a"
    ]

    func load(
        session: PlaybackSessionInfo,
        settings: AppSettings,
        version: MediaVersion? = nil,
        isEpisode: Bool = false,
        audioOnly: Bool = false,
        durationMs: Int64 = 0,
        initialPositionMs: Int64? = nil,
        roomStart: (() -> RoomPlaybackStart?)? = nil,
        preferredTracks: ScopedTrackPref? = nil,
        permitsAutoSkip: (() -> Bool)? = nil,
        onAutoSkip: ((Int64) -> Void)? = nil,
        onActivity: PlaybackReporter.ActivityHandler? = nil,
        onProgress: @escaping (Int64, Int64, String) -> Void,
        onEnded: @escaping () -> Void
    ) {
        stop()
        var session = session
        var settings = settings
        let start = roomStart?()
        if let start, let roomStart {
            settings.playbackDefaults.speed = start.rate
            session.resumePositionMs = start.position
            self.roomStart = PendingRoomStart(refresh: roomStart)
        }
        self.preferredTracks = preferredTracks
        self.serverMarkers = session.markers
        self.currentChapters = session.chapters
        self.episodePlayback = isEpisode
        self.markerRuntime.didResolve(durationMs)
        self.embeddedChapters = []
        self.chapterChecks = 0
        self.markers = SkipMarkers.resolve(chapters: session.chapters, markers: session.markers, durationMs: durationMs, isEpisode: isEpisode)
        self.audioStreams = session.audioStreams
        self.subtitleStreams = session.subtitleStreams
        self.currentSettings = settings
        self.onActivity = onActivity
        self.onProgressReport = onProgress
        self.onEnded = onEnded
        self.permitsAutoSkip = permitsAutoSkip
        self.onAutoSkip = onAutoSkip
        self.endState = .active
        self.playbackError = nil
        self.isBuffering = true
        self.selectedAudioId = session.audioStreams.first(where: { $0.isSelected })?.id ?? session.audioStreams.first?.id
        self.selectedSubtitleId = session.subtitleStreams.first(where: { $0.isSelected && !$0.isExternal })?.id

        usesMpvBackend = false
        avSession = session
        let defaults = settings.playbackDefaults
        videoZoom = max(0.5, min(3, defaults.zoom))
        videoFit = defaults.fit
        playbackSpeed = max(0.25, min(3, defaults.speed))
        volume = min(1, max(0, defaults.volume))
        avPlayer.volume = Float(volume)
        avPlayer.isMuted = isMuted
        audioDelayMs = defaults.audioDelayMs
        subtitleDelayMs = defaults.subtitleDelayMs
        currentTimeMs = start?.position ?? initialPositionMs ?? (session.resumePositionMs > 3000 ? session.resumePositionMs : 0)
        self.durationMs = durationMs
        let container = (session.container ?? "").lowercased()
        let video = version?.videoCodec?.lowercased() ?? ""
        let audio = (session.audioStreams.first(where: { $0.isSelected })?.codec ?? version?.audioCodec ?? "").lowercased()
        let needsConversion = !Self.avNativeContainers.contains(container)
            || ["vp8", "vp9", "mpeg2video", "vc1", "wmv3", "vvc", "vvc1", "h266", "vvi1"].contains(video)
            || ["truehd", "dts", "dca", "dts-hd", "vorbis"].contains(audio)
        let direct = URL(string: session.streamUrl)
        let hls = session.isOffline ? nil : session.hlsStreamUrl.flatMap { $0.isEmpty ? nil : URL(string: $0) }
        avRoute = AVPlaybackRoute(preferred: needsConversion ? hls ?? direct : direct, hls: hls)
        isPlaying = start?.playing ?? true
        subtitleChoice = .restore(preferredTracks, session: session, route: avRoute)
        // An explicit Plex burn-in needs AV playback even for direct-play media.
        #if os(macOS)
        if plexSubtitleID == nil, LibMpvLoader.shared.isAvailable {
            let initialAudioIdx = session.audioStreams.filter { !$0.isExternal }.firstIndex(where: { $0.id == self.selectedAudioId })
            let embeddedSubs = session.subtitleStreams.filter { !$0.isExternal }
            let initialSubIdx = embeddedSubs.firstIndex { $0.id == selectedSubtitleId }

            if mpvBackend.start(
                url: session.streamUrl,
                headers: session.headers,
                resumeMs: session.resumePositionMs,
                paused: !isPlaying,
                settings: settings,
                initialAudioOrdinal: initialAudioIdx,
                initialSubtitleOrdinal: initialSubIdx
            ) {
                usesMpvBackend = true
                backendName = "libmpv (VideoToolbox)"
                startMpvPolling()
                showToast(session.isOffline ? "Offline • libmpv" : (session.isDirectPlay ? "Direct Play • libmpv" : "Transcode • libmpv"))
                return
            }
        }
        #endif

        #if os(iOS)
        // Plex also indexes audio-only parts in movie and TV sections.
        // Never discard video merely because the summary lacks its codec.
        self.audioOnly = audioOnly || (video.isEmpty && !audio.isEmpty &&
            version?.streams.contains { $0.kind == .video } == false &&
            (version?.streams.contains { $0.kind == .audio } == true || ["ac3", "dts"].contains(container)))
        expectsVideo = !video.isEmpty || version?.streams.contains { $0.kind == .video } == true
        protectedStream = video == "encv" || audio == "enca" || version?.audioCodec?.lowercased() == "enca"
        let directFile = plexSubtitleID == nil && session.isDirectPlay && !["m3u8", "hls"].contains(container)
        let preferNative = avRoute.prefersPictureInPicture(enabled: automaticPiP, audioOnly: self.audioOnly,
            shader: settings.shaderPreset, needsConversion: needsConversion, session: session)
        canRetryWithMpv = directFile && preferNative
        if directFile && !preferNative && startMobileMpv(session, settings: settings) { return }
        #endif
        beginPlayback(restarting: false)
    }

    #if os(iOS)
    // Use a system-compatible item only for the lifetime of an explicit PiP
    // request. The original MKV, tracks and reporter stay authoritative.
    func preparePictureInPicture() -> Bool {
        guard usesMpvBackend else { return avPlayer.currentItem != nil }
        guard !audioOnly, var session = avSession, let preferred = avRoute.preferred else { return false }
        let url: URL
        if let plex = PlexHLS(preferred, restarting: true) {
            guard let converted = plex.pictureInPictureURL(audioID: selectedAudioId, subtitleID: selectedSubtitleId)
                else { return false }
            url = converted
        } else {
            url = preferred
        }
        for i in session.audioStreams.indices {
            session.audioStreams[i].isSelected = session.audioStreams[i].id == selectedAudioId
        }
        for i in session.subtitleStreams.indices {
            session.subtitleStreams[i].isSelected = session.subtitleStreams[i].id == selectedSubtitleId
        }
        inlineSession = session
        mpvPollTimer?.invalidate()
        mpvBackend.stop()
        usesMpvBackend = false
        retryPlexStart = false
        startAVItem(url, session: session)
        return true
    }

    func finishPictureInPicture() {
        guard let session = inlineSession else { return }
        inlineSession = nil
        guard endState == .active, let settings = currentSettings else { return }
        clearAVObservers()
        avPlayer.pause()
        avPlayer.replaceCurrentItem(with: nil)
        pendingSeekMs = nil
        avSession = session
        selectedAudioId = session.audioStreams.first(where: { $0.isSelected })?.id
        selectedSubtitleId = session.subtitleStreams.first(where: { $0.isSelected })?.id
        playbackError = nil
        opened = false
        isBuffering = true
        if !startMobileMpv(session, settings: settings) { beginPlayback(restarting: true) }
    }

    private func startMobileMpv(_ session: PlaybackSessionInfo, settings: AppSettings) -> Bool {
        let sound = AVAudioSession.sharedInstance()
        try? sound.setCategory(.playback, mode: self.audioOnly ? .default : .moviePlayback)
        try? sound.setActive(true)
        if mpvBackend.start(session: session, settings: settings, muted: isMuted, paused: !isPlaying,
                            startMs: currentTimeMs, audioOnly: self.audioOnly) {
            usesMpvBackend = true
            usingHLS = false
            mpvStall = MpvStallMonitor()
            backendName = "libmpv"
            if !self.audioOnly {
                mpvBackend.fit(fittingThumbnail ? .fit : videoFit)
                setZoom(videoZoom, notify: false)
            }
            startMpvPolling()
            return true
        }
        return false
    }
    #endif

    func retryPlayback() {
        isPlaying = true
        if subtitleChoice.retryWithoutPlex(saved: preferredTracks) {
            subtitlePreferenceChanged.send()
        }
        beginPlayback(restarting: true)
    }

    func refreshSubtitles(_ streams: [MediaStream]) {
        subtitleStreams = streams
        avSession?.subtitleStreams = streams
    }

    var missingPlexSubtitles: [MediaStream] {
        subtitleStreams.filter { stream in
            stream.kind == .subtitle && stream.id != plexSubtitleID &&
                (plexSubtitleID != nil || !avSubtitleIDs.contains(stream.id))
        }
    }

    @discardableResult
    func reloadPlexSubtitles(_ stream: MediaStream?) -> Bool {
        guard !usesMpvBackend, let session = avSession else { return false }
        if let stream, !subtitleStreams.contains(where: { $0.id == stream.id && $0.kind == .subtitle }) {
            return false
        }
        guard let url = avRoute.reloadURL(burning: stream?.id) else {
            showToast("Plex could not provide this subtitle.")
            return false
        }
        subtitleChoice = stream.map { .pendingPlex($0.id) } ?? .off
        selectedSubtitleId = nil
        // startAVItem captures currentTimeMs and seeks before resuming,
        // retaining the current play/pause state and progress reporter.
        startAVItem(url, session: session, restarting: stream == nil)
        return true
    }

    private func beginPlayback(restarting: Bool) {
        guard let session = avSession, let url = avRoute.reloadURL(burning: plexSubtitleID) else {
            confirmActivity(.stopped)
            isBuffering = false
            playbackError = "The server did not provide a playable address."
            return
        }
        #if !os(macOS)
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
        try? AVAudioSession.sharedInstance().setActive(true)
        #if os(tvOS)
        if let currentSettings { TVAudioOutput.begin(avPlayer, settings: currentSettings) }
        #endif
        #endif
        retryPlexStart = !restarting
        startAVItem(url, session: session, restarting: restarting)
    }

    private func startAVItem(_ url: URL, session: PlaybackSessionInfo, restarting: Bool = false) {
        clearAVObservers()
        // A replacement item can inherit the previous item's nonzero rate.
        avPlayer.pause()
        confirmActivity(.stopped)
        opened = false
        playbackError = nil
        isBuffering = true
        avPlayer.volume = Float(volume)
        avPlayer.isMuted = isMuted
        endState = .active
        pendingSeekMs = currentTimeMs > 0 ? currentTimeMs : nil
        usingHLS = url.pathExtension.lowercased() == "m3u8"
        backendName = usingHLS ? "AVFoundation · HLS" : "AVFoundation"
        guard let plex = PlexHLS(url, restarting: restarting) else {
            attachAVItem(url, session: session)
            return
        }
        avPlayer.replaceCurrentItem(with: nil)
        preparationTask = Task { [weak self] in
            await plex.prepare()
            guard !Task.isCancelled else { return }
            self?.attachAVItem(plex.playlist, session: session)
        }
    }

    private func attachAVItem(_ url: URL, session: PlaybackSessionInfo) {
        let fields = Dictionary(session.headers.map { ($0.key, $0.value) }, uniquingKeysWith: { _, last in last })
        let asset = AVURLAsset(url: url, options: fields.isEmpty ? nil : ["AVURLAssetHTTPHeaderFieldsKey": fields])
        let item = AVPlayerItem(asset: asset)
        if let currentSettings, let seconds = cacheAheadSeconds(target: currentSettings.cacheAhead) {
            item.preferredForwardBufferDuration = Double(seconds)
        }
        item.appliesPerFrameHDRDisplayMetadata = currentSettings?.hdrEnabled ?? true
        #if os(iOS)
        // Keep a live conversion responsive during the PiP handoff even if
        // a long read-ahead buffer was selected for direct playback.
        if inlineSession != nil { item.preferredForwardBufferDuration = 3 }
        if audioOnly && !session.isOffline { item.preferredPeakBitRate = currentSettings?.audioQuality.preferredBitRate ?? 0 }
        #endif
        avPlayer.replaceCurrentItem(with: item)
        markerRuntime.beginItem()
        setupAVObservers(item)
        if isPlaying { monitorStall(item) }
        avStatusObserver = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
            Task { @MainActor in
                guard let self, self.avPlayer.currentItem === item else { return }
                switch item.status {
                case .readyToPlay:
                    if let start = self.roomStart?.resolve() {
                        self.currentTimeMs = start.position
                        self.pendingSeekMs = start.position > 0 ? start.position : nil
                        self.playbackSpeed = start.rate
                        self.isPlaying = start.playing
                    }
                    self.roomStart = nil
                    // A second scrub can arrive while AVPlayer completes the first seek.
                    while let target = self.pendingSeekMs {
                        // An HLS conversion may not have a frame at the exact
                        // millisecond reported by the original file.
                        let tolerance = self.usingHLS ? CMTime(value: 500, timescale: 1000) : .zero
                        await self.avPlayer.seek(to: CMTime(value: target, timescale: 1000),
                                                 toleranceBefore: tolerance, toleranceAfter: tolerance)
                        guard self.avPlayer.currentItem === item else { return }
                        if self.pendingSeekMs == target { self.pendingSeekMs = nil }
                    }
                    #if os(iOS)
                    if self.expectsVideo && !self.usingHLS && (self.avRoute.hasFallback || self.canRetryWithMpv),
                       let tracks = try? await asset.loadTracks(withMediaType: .video), tracks.isEmpty {
                        self.failAVItem(item)
                        return
                    }
                    guard self.avPlayer.currentItem === item else { return }
                    #endif
                    #if os(tvOS)
                    await self.updateDialogueMix(item)
                    guard self.avPlayer.currentItem === item else { return }
                    #endif
                    let audio = try? await asset.loadMediaSelectionGroup(for: .audible)
                    let subtitles = try? await asset.loadMediaSelectionGroup(for: .legible)
                    guard self.avPlayer.currentItem === item, item.status == .readyToPlay else { return }
                    self.restoreAVTracks(item: item, audio: audio, subtitles: subtitles)
                    self.opened = true
                    if self.subtitleChoice.confirmReload() {
                        self.subtitlePreferenceChanged.send()
                    }
                    switch self.avTransport {
                    case .waiting: return
                    case .play(let rate):
                        #if os(iOS)
                        if self.inlineSession != nil {
                            self.avPlayer.playImmediately(atRate: rate)
                        } else {
                            self.avPlayer.rate = rate
                        }
                        #else
                        self.avPlayer.rate = rate
                        #endif
                    case .pause:
                        // An already paused fallback emits no time-control transition.
                        self.confirmActivity(.paused)
                        self.isBuffering = false
                        self.stallTask?.cancel()
                    }
                case .failed:
                    self.failAVItem(item)
                default: break
                }
            }
        }
    }

    private func monitorStall(_ item: AVPlayerItem) {
        stallTask?.cancel()
        stallTask = Task { [weak self, weak item] in
            try? await Task.sleep(for: .seconds(25))
            guard !Task.isCancelled, let self, let item, self.isBuffering, self.isPlaying else { return }
            self.failAVItem(item)
        }
    }

    private func failAVItem(_ item: AVPlayerItem) {
        guard avPlayer.currentItem === item else { return }
        #if os(iOS)
        if inlineSession != nil {
            finishPictureInPicture()
            return
        }
        // Try the original file once if the system decoder or conversion fails.
        if canRetryWithMpv, plexSubtitleID == nil, let session = avSession, let settings = currentSettings {
            canRetryWithMpv = false
            if startMobileMpv(session, settings: settings) {
                clearAVObservers()
                avPlayer.pause()
                avPlayer.replaceCurrentItem(with: nil)
                pendingSeekMs = nil
                return
            }
        }
        #endif
        // Consume the alternate once. Never bounce back to a broken direct URL.
        if plexSubtitleID == nil, let session = avSession, let hls = avRoute.takeFallback() {
            startAVItem(hls, session: session)
            return
        }
        if retryPlexStart, let session = avSession, let url = (item.asset as? AVURLAsset)?.url,
           PlexHLS(url) != nil {
            retryPlexStart = false
            startAVItem(url, session: session, restarting: true)
            return
        }
        clearAVObservers()
        confirmActivity(.stopped)
        avPlayer.replaceCurrentItem(with: nil)
        isBuffering = false
        isPlaying = false
        #if os(iOS)
        if protectedStream {
            playbackError = "This version is marked as encrypted. Choose an unprotected version or use the service that provided it."
            return
        }
        #endif
        playbackError = avSession?.isOffline == true
            ? "This download could not be played. Check that the file is available in a supported format."
            : "Check your server connection and whether the server can convert this video."
    }

    private func avIdentities(_ group: AVMediaSelectionGroup?, streams: [MediaStream]) -> [String?] {
        guard let group else { return [] }
        let options = group.options.map { option in
            // Use AVFoundation's persistent option representation when provider
            // metadata is ambiguous. Store only a digest of the native identity.
            let data = try? PropertyListSerialization.data(fromPropertyList: option.propertyList(), format: .xml, options: 0)
            let key = data.map { Data(SHA256.hash(data: $0)).base64EncodedString() } ?? ""
            return NativeTrack(key: key, language: option.extendedLanguageTag ?? option.locale?.identifier,
                               forced: option.hasMediaCharacteristic(.containsOnlyForcedSubtitles))
        }
        return NativeTrack.identities(options, streams: streams)
    }

    private func restoreAVTracks(item: AVPlayerItem, audio: AVMediaSelectionGroup?, subtitles: AVMediaSelectionGroup?) {
        avAudio = audio
        avSubtitles = subtitles
        avAudioIDs = avIdentities(audio, streams: audioStreams)
        avSubtitleIDs = avIdentities(subtitles, streams: subtitleStreams)
        func restore(_ group: AVMediaSelectionGroup?, ids: [String?], sessionID: String? = nil,
                     savedID: String?, off: Bool) -> String? {
            guard let group else { return nil }
            if off && group.allowsEmptySelection {
                item.select(nil, in: group)
                return nil
            }
            if let index = NativeTrack.selectionIndex(in: ids, sessionID: sessionID, savedID: savedID) {
                item.select(group.options[index], in: group)
                return ids[index]
            }
            guard let actual = item.currentMediaSelection.selectedMediaOption(in: group),
                  let index = group.options.firstIndex(of: actual) else { return nil }
            return ids[index]
        }
        selectedAudioId = restore(audio, ids: avAudioIDs, sessionID: sessionAudioID,
                                  savedID: preferredTracks?.audioStreamId, off: false)
        selectedSubtitleId = restore(subtitles, ids: avSubtitleIDs, savedID: subtitleChoice.nativeID,
                                     off: subtitleChoice == .off || plexSubtitleID != nil)
    }

    func selectAVTrack(_ option: AVMediaSelectionOption?, in group: AVMediaSelectionGroup) -> Bool {
        guard let item = avPlayer.currentItem, group === avAudio || group === avSubtitles else { return false }
        let audio = group === avAudio
        let ids = audio ? avAudioIDs : avSubtitleIDs
        let id = option.flatMap { group.options.firstIndex(of: $0) }.flatMap { ids[$0] }
        item.select(option, in: group)
        if audio {
            sessionAudioID = id
            selectedAudioId = id
        } else {
            selectedSubtitleId = id
            subtitleChoice = id.map(AVSubtitleChoice.native) ?? (option == nil ? .off : .automatic)
        }
        if option != nil && id == nil {
            showToast("This track can only be selected for this playback.")
            return false
        }
        return true
    }

    private func clearAVObservers() {
        preparationTask?.cancel()
        preparationTask = nil
        stallTask?.cancel()
        stallTask = nil
        avNotifications.removeAll()
        avStatusObserver?.invalidate()
        avStatusObserver = nil
        avPlaybackObserver?.invalidate()
        avPlaybackObserver = nil
        if let obs = avTimeObserver {
            avPlayer.removeTimeObserver(obs)
            avTimeObserver = nil
        }
        avAudio = nil
        avSubtitles = nil
    }

    // MARK: - libmpv Polling

    #if os(macOS) || os(iOS)
    private func fallBackFromMpv() {
        mpvPollTimer?.invalidate()
        mpvBackend.stop()
        usesMpvBackend = false
        beginPlayback(restarting: false)
    }

    private func startMpvPolling() {
        if let initial = subtitleStreams.first(where: { $0.isSelected && $0.isExternal }) {
            selectSubtitleStream(initial, ordinal: nil, restoring: true)
        }
        markerRuntime.beginItem()
        mpvPollTimer?.invalidate()
        mpvPollTimer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] timer in
            Task { @MainActor in
                guard let self, self.mpvPollTimer === timer, self.usesMpvBackend else { return }
                #if os(iOS)
                let failed = self.mpvBackend.failed(video: !self.audioOnly)
                #else
                let failed = self.mpvBackend.failed()
                #endif
                if failed {
                    self.fallBackFromMpv()
                    return
                }
                guard self.mpvBackend.ready else { return }
                if !self.opened { self.opened = true }
                if let start = self.roomStart?.resolve() {
                    self.seek(toMs: start.position)
                    self.playbackSpeed = start.rate
                    self.mpvBackend.setDouble("speed", start.rate)
                    self.mpvBackend.setFlag("pause", !start.playing)
                    self.isPlaying = start.playing
                }
                self.roomStart = nil
                if let posSec = self.mpvBackend.getDouble("time-pos"), posSec.isFinite {
                    self.currentTimeMs = max(0, Int64(posSec * 1000))
                }
                if let seconds = self.mpvBackend.getDouble("duration") {
                    self.updateDuration(seconds)
                }
                let eof = self.mpvBackend.getFlag("eof-reached")
                if eof == false { self.endState = .active }
                let paused = self.mpvBackend.getFlag("pause")
                if let paused { self.isPlaying = !paused && eof != true }
                let pausedForCache = self.mpvBackend.getFlag("paused-for-cache") ?? false
                let coreIdle = self.mpvBackend.getFlag("core-idle") ?? false
                self.isBuffering = pausedForCache || (coreIdle && self.durationMs == 0)

                #if os(iOS)
                if self.mpvStall.timedOut(position: self.currentTimeMs,
                                          buffering: pausedForCache || coreIdle,
                                          playing: self.isPlaying,
                                          ended: eof == true || self.endState != .active) {
                    self.fallBackFromMpv()
                    return
                }
                #endif

                if paused == false, !pausedForCache, self.mpvBackend.getFlag("core-idle") == false, eof != true {
                    self.playbackStarted()
                } else if paused == true, eof != true {
                    self.confirmActivity(.paused)
                }
                self.loadEmbeddedChaptersIfReady()
                if let settings = self.currentSettings {
                    self.updateActiveMarker(settings: settings)
                }

                if self.hasStarted && self.endState == .active && self.durationMs > 0 && (self.lastReportedMs < 0 || abs(self.currentTimeMs - self.lastReportedMs) >= 10_000) {
                    self.lastReportedMs = self.currentTimeMs
                    self.onProgressReport?(self.currentTimeMs, self.durationMs, self.isPlaying ? "playing" : "paused")
                }

                if eof == true, self.hasStarted || self.durationMs > 0 {
                    self.playbackEnded()
                }
            }
        }
    }
    #endif

    // MARK: - AVPlayer Observers

    private func setupAVObservers(_ item: AVPlayerItem) {
        avPlaybackObserver = avPlayer.observe(\.timeControlStatus, options: [.new]) { [weak self] _, _ in
            Task { @MainActor in
                guard let self, self.avPlayer.currentItem === item, item.status == .readyToPlay,
                      self.opened, !self.initialSeekPending else { return }
                let status = self.avPlayer.timeControlStatus
                self.isBuffering = status == .waitingToPlayAtSpecifiedRate
                self.isPlaying = status != .paused
                if status == .playing { self.playbackStarted() }
                else if status == .paused { self.confirmActivity(.paused) }
                if self.isBuffering { self.monitorStall(item) } else { self.stallTask?.cancel() }
            }
        }
        let interval = CMTime(seconds: 0.5, preferredTimescale: 600)
        avTimeObserver = avPlayer.addPeriodicTimeObserver(forInterval: interval, queue: .main) { [weak self] time in
            Task { @MainActor in
                guard let self, self.avPlayer.currentItem === item, item.status == .readyToPlay,
                      self.opened, !self.initialSeekPending, !self.isBuffering, self.endState == .active else { return }
                let secs = CMTimeGetSeconds(time)
                if secs.isFinite && secs >= 0 {
                    self.currentTimeMs = Int64(secs * 1000)
                }
                if let dur = self.avPlayer.currentItem?.duration, dur.isNumeric {
                    self.updateDuration(CMTimeGetSeconds(dur))
                }
                if let settings = self.currentSettings {
                    self.updateActiveMarker(settings: settings)
                }
                if self.hasStarted && self.endState == .active && self.durationMs > 0 && (self.lastReportedMs < 0 || abs(self.currentTimeMs - self.lastReportedMs) >= 10_000) {
                    self.lastReportedMs = self.currentTimeMs
                    self.onProgressReport?(self.currentTimeMs, self.durationMs, self.isPlaying ? "playing" : "paused")
                }
            }
        }

        NotificationCenter.default.publisher(for: AVPlayerItem.failedToPlayToEndTimeNotification, object: item)
            .sink { [weak self] _ in Task { @MainActor in self?.failAVItem(item) } }
            .store(in: &avNotifications)
        NotificationCenter.default.publisher(for: AVPlayerItem.didPlayToEndTimeNotification, object: item)
            .sink { [weak self] _ in
                Task { @MainActor in
                    guard let self, self.avPlayer.currentItem === item else { return }
                    self.playbackEnded()
                }
            }.store(in: &avNotifications)
    }

    #if os(tvOS)
    private func updateDialogueMix(_ item: AVPlayerItem) async {
        guard let settings = currentSettings, settings.audioChannelLimit == .stereo,
              settings.centerChannelBoost, !settings.audioPassthrough, !usingHLS,
              !["m3u8", "hls"].contains(avSession?.container?.lowercased() ?? ""),
              AVAudioSession.sharedInstance().outputNumberOfChannels == 2 else {
            item.audioMix = nil
            return
        }
        let mix = await DialogueMix.make(for: item.asset)
        guard avPlayer.currentItem === item, currentSettings?.audioChannelLimit == .stereo,
              currentSettings?.centerChannelBoost == true, currentSettings?.audioPassthrough == false else { return }
        item.audioMix = mix
    }
    #endif

    func updateSettings(_ settings: AppSettings, replacing old: AppSettings) {
        guard avSession != nil else { return }
        let before = old.playbackDefaults
        let after = settings.playbackDefaults
        #if os(iOS)
        let music = audioOnly
        #else
        let music = false
        #endif
        if !music {
            if before.zoom != after.zoom { setZoom(after.zoom, notify: false) }
            if before.fit != after.fit { videoFit = after.fit }
            if before.audioDelayMs != after.audioDelayMs { setAudioDelay(ms: after.audioDelayMs) }
            if before.subtitleDelayMs != after.subtitleDelayMs { setSubtitleDelay(ms: after.subtitleDelayMs) }
            if before.volume != after.volume {
                volume = min(1, max(0, after.volume))
                avPlayer.volume = Float(volume)
                #if os(macOS) || os(iOS)
                if usesMpvBackend { mpvBackend.setDouble("volume", volume * 100) }
                #endif
            }
        }
        if let item = avPlayer.currentItem {
            if old.cacheAhead != settings.cacheAhead {
                item.preferredForwardBufferDuration = Double(cacheAheadSeconds(target: settings.cacheAhead) ?? 0)
            }
            if old.hdrEnabled != settings.hdrEnabled { item.appliesPerFrameHDRDisplayMetadata = settings.hdrEnabled }
            if music && old.audioQuality != settings.audioQuality && avSession?.isOffline == false {
                item.preferredPeakBitRate = settings.audioQuality.preferredBitRate
            }
        }
        #if os(tvOS)
        if old.audioChannelLimit != settings.audioChannelLimit || old.audioPassthrough != settings.audioPassthrough ||
            old.centerChannelBoost != settings.centerChannelBoost {
            TVAudioOutput.begin(avPlayer, settings: settings)
            if let item = avPlayer.currentItem {
                Task { await updateDialogueMix(item) }
            }
        }
        #endif
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            for (name, value) in PlaybackOutput.liveMpvOptions(from: old, to: settings, audioOnly: music) {
                mpvBackend.setString(name, value)
            }
        }
        if usesMpvBackend, !music, old.shaderPreset != settings.shaderPreset {
            #if os(iOS)
            if !mpvBackend.setShaderPreset(settings.shaderPreset) {
                showToast("This shader is unavailable on this renderer.")
            }
            #else
            if let paths = AppleShaders.paths(for: settings.shaderPreset, compute: Self.computeShaders) {
                mpvBackend.setString("glsl-shaders", paths)
            } else {
                mpvBackend.setString("glsl-shaders", "")
                showToast("This shader is unavailable on this renderer.")
            }
            #endif
        }
        #endif
        if settings.discordRpcEnabled, currentSettings?.discordRpcEnabled == false, confirmedActivity != .stopped {
            onActivity?(confirmedActivity, currentTimeMs, durationMs)
        }
        currentSettings = settings
        if !music { updateActiveMarker(settings: settings) }
    }

    private func updateActiveMarker(settings: AppSettings) {
        let found = SkipMarkers.active(at: currentTimeMs, markers: markers, settings: settings, dismissed: &dismissedMarkers)
        if found != observedMarker {
            observedMarker = found
            markerEnteredAt = nil
        }
        guard let marker = found else {
            activeMarker = nil
            autoSkipCountdown = nil
            return
        }
        activeMarker = marker
        guard settings.skipMode(for: marker.kind) == .autoSkip else {
            markerEnteredAt = nil
            autoSkipCountdown = nil
            return
        }
        guard isPlaying, !isBuffering, permitsAutoSkip?() != false else {
            markerEnteredAt = nil
            autoSkipCountdown = nil
            return
        }
        if markerEnteredAt == nil { markerEnteredAt = Date() }
        let remaining = Double(settings.autoSkipDelaySeconds ?? 5) - Date().timeIntervalSince(markerEnteredAt ?? Date())
        autoSkipCountdown = max(0, Int(ceil(remaining)))
        if remaining <= 0 {
            skipActiveMarker()
            onAutoSkip?(currentTimeMs)
        }
    }

    private func updateDuration(_ seconds: Double) {
        guard seconds.isFinite, seconds > 0, seconds * 1000 < Double(Int64.max) else { return }
        durationMs = Int64(seconds * 1000)
        if markerRuntime.needsResolution(durationMs) {
            markerRuntime.didResolve(durationMs)
            resolveMarkers()
        }
    }

    private func resolveMarkers() {
        markers = SkipMarkers.resolve(chapters: currentChapters, embedded: embeddedChapters,
            markers: serverMarkers, durationMs: markerRuntime.resolved, isEpisode: episodePlayback)
    }

    #if os(macOS) || os(iOS)
    private func loadEmbeddedChaptersIfReady() {
        guard embeddedChapters.isEmpty, chapterChecks < 40, durationMs > 0 else { return }
        chapterChecks += 1
        #if os(iOS)
        let embedded = mpvBackend.chapters
        #else
        guard let countValue = mpvBackend.getDouble("chapter-list/count"), countValue.isFinite,
              countValue > 0, countValue <= 1000 else { return }
        let count = Int(countValue)
        var embedded: [Chapter] = []
        for index in 0..<count {
            guard let seconds = mpvBackend.getDouble("chapter-list/\(index)/time"), seconds.isFinite, seconds >= 0 else { continue }
            embedded.append(Chapter(id: "embedded-\(index)", title: mpvBackend.getString("chapter-list/\(index)/title") ?? "",
                startMs: Int64(seconds * 1000), endMs: 0, thumbUrl: nil))
        }
        #endif
        guard !embedded.isEmpty else { return }
        embeddedChapters = embedded
        if currentChapters.isEmpty { currentChapters = embedded }
        resolveMarkers()
    }
    #endif

    // MARK: - Playback Controls

    func togglePlayPause() {
        roomStart = nil
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            if endState.needsRewind { seek(toMs: 0) }
            let nextPaused = isPlaying
            mpvBackend.setFlag("pause", nextPaused)
            isPlaying = !nextPaused
            showToast(isPlaying ? "Playing" : "Paused")
            if hasStarted { onProgressReport?(currentTimeMs, durationMs, isPlaying ? "playing" : "paused") }
            return
        }
        #endif
        guard avSession != nil, playbackError == nil else { return }
        isPlaying.toggle()
        switch avTransport {
        case .waiting:
            if isPlaying, let item = avPlayer.currentItem {
                monitorStall(item)
            } else {
                stallTask?.cancel()
            }
            return
        case .pause:
            avPlayer.pause()
        case .play(let rate):
            if endState.needsRewind { seek(toMs: 0) }
            avPlayer.rate = rate
        }
        if hasStarted { onProgressReport?(currentTimeMs, durationMs, isPlaying ? "playing" : "paused") }
    }

    func seek(toMs ms: Int64) {
        let clamped = max(0, durationMs > 0 ? min(ms, durationMs) : ms)
        currentTimeMs = clamped
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            endState.seek(to: clamped, duration: durationMs, asynchronous: true)
            mpvBackend.command(["seek", String(format: "%.3f", Double(clamped) / 1000.0), "absolute"])
            return
        }
        #endif
        endState.seek(to: clamped, duration: durationMs, asynchronous: false)
        guard avSession != nil else { return }
        roomStart = nil
        guard avPlayer.currentItem?.status == .readyToPlay, !initialSeekPending else {
            pendingSeekMs = clamped
            return
        }
        avPlayer.seek(to: CMTime(value: clamped, timescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero)
    }

    func seekRelative(seconds: Double) {
        seek(toMs: currentTimeMs + Int64(seconds * 1000))
        #if !os(iOS)
        showToast(seconds >= 0 ? "+\(Int(seconds))s" : "\(Int(seconds))s")
        #endif
    }

    func setSpeed(_ speed: Double) {
        playbackSpeed = max(0.25, min(8.0, speed))
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            mpvBackend.setDouble("speed", playbackSpeed)
            showToast(String(format: "Speed %gx", playbackSpeed))
            return
        }
        #endif
        roomStart?.selectedRate = playbackSpeed
        if case .play(let rate) = avTransport { avPlayer.rate = rate }
        showToast(String(format: "Speed %gx", playbackSpeed))
    }

    func setZoom(_ scale: Double, notify: Bool = true) {
        guard scale.isFinite else { return }
        videoZoom = max(0.5, min(3.0, scale))
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            // mpv video-zoom uses log2 scale (0 = 100%, 1 = 200%, -1 = 50%)
            mpvBackend.setDouble("video-zoom", fittingThumbnail ? 0 : log2(videoZoom))
        }
        #endif
        if notify { showToast("Zoom \(Int((videoZoom * 100).rounded()))%") }
    }

    func setVolume(_ vol: Double) {
        volume = max(0.0, min(1.0, vol))
        if volume > 0 && isMuted {
            isMuted = false
            #if os(macOS) || os(iOS)
            if usesMpvBackend { mpvBackend.setFlag("mute", false) }
            #endif
            avPlayer.isMuted = false
        }
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            mpvBackend.setDouble("volume", volume * 100.0)
            return
        }
        #endif
        avPlayer.volume = Float(volume)
    }

    func toggleMute() {
        isMuted.toggle()
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            mpvBackend.setFlag("mute", isMuted)
            showToast(isMuted ? "Muted" : "Unmuted")
            return
        }
        #endif
        avPlayer.isMuted = isMuted
        showToast(isMuted ? "Muted" : "Unmuted")
    }

    func selectAudioStream(_ stream: MediaStream, ordinal: Int) {
        selectedAudioId = stream.id
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            sessionAudioID = stream.id
            mpvBackend.setString("aid", String(ordinal + 1))
        }
        #endif
        showToast("Audio: \(stream.displayTitle)")
    }

    func selectSubtitleStream(_ stream: MediaStream?, ordinal: Int?, restoring: Bool = false) {
        #if os(macOS) || os(iOS)
        guard usesMpvBackend else { return }
        let command: [String]
        if let stream {
            if stream.isExternal {
                guard let url = stream.externalUrl, !url.isEmpty else { return }
                command = ["sub-add", url, "select"]
            } else {
                let embedded = subtitleStreams.filter { !$0.isExternal }
                guard let index = embedded.firstIndex(where: { $0.id == stream.id }) ?? ordinal else { return }
                command = ["set", "sid", String(index + 1)]
            }
        } else {
            command = ["set", "sid", "no"]
        }
        mpvBackend.selectSubtitle(command) { [weak self] success in
            guard let self, self.usesMpvBackend else { return }
            guard success else {
                self.showToast("Could not load subtitles.")
                return
            }
            self.selectedSubtitleId = stream?.id
            guard !restoring else { return }
            self.subtitleChoice = stream.map { .native($0.id) } ?? .off
            self.subtitlePreferenceChanged.send()
            self.showToast(stream.map { "Subtitles: \($0.displayTitle)" } ?? "Subtitles Off")
        }
        #endif
    }

    func setAudioDelay(ms: Int32) {
        audioDelayMs = ms
        #if os(macOS) || os(iOS)
        if usesMpvBackend {
            mpvBackend.setDouble("audio-delay", Double(ms) / 1000.0)
        }
        #endif
    }

    func setSubtitleDelay(ms: Int32) {
        subtitleDelayMs = ms
        #if os(macOS) || os(iOS)
        if usesMpvBackend { mpvBackend.setDouble("sub-delay", Double(ms) / 1000) }
        #endif
    }

    func skipActiveMarker() {
        guard let m = activeMarker else { return }
        dismissedMarkers.insert(m)
        activeMarker = nil
        autoSkipCountdown = nil
        seek(toMs: m.endMs)
        showToast(m.kind.skippedLabel)
    }

    func dismissSkipMarker() {
        if let activeMarker { dismissedMarkers.insert(activeMarker) }
        activeMarker = nil
        autoSkipCountdown = nil
    }

    func setSleepTimer(minutes: Int?, endOfVideo: Bool = false) {
        sleepTimer?.invalidate()
        sleepTimer = nil
        if endOfVideo {
            sleep.minutes = 0
            showToast("Sleep at End of Video")
            return
        }
        guard let mins = minutes, mins > 0 else {
            sleep.minutes = nil
            showToast("Sleep Timer Off")
            return
        }
        sleep.minutes = mins
        showToast("Sleep Timer: \(mins)m")
        sleepTimer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] timer in
            Task { @MainActor in
                guard let self, self.sleepTimer === timer, let rem = self.sleepTimerMinutesRemaining else { return }
                if rem <= 1 {
                    self.sleepTimer?.invalidate()
                    self.sleepTimer = nil
                    self.sleep.expire()
                    self.roomStart = nil
                    if self.isPlaying { self.togglePlayPause() }
                    self.showToast("Sleep Timer: Paused")
                } else {
                    self.sleep.minutes = rem - 1
                }
            }
        }
    }

    func showToast(_ message: String) {
        osdToast = message
        Task {
            try? await Task.sleep(nanoseconds: 1_800_000_000)
            if osdToast == message {
                osdToast = nil
            }
        }
    }

    func stop() {
        confirmActivity(.stopped)
        onActivity = nil
        opened = false
        sleepTimer?.invalidate()
        sleepTimer = nil
        mpvPollTimer?.invalidate()
        mpvPollTimer = nil
        clearAVObservers()
        pendingSeekMs = nil
        avSession = nil
        #if os(iOS)
        inlineSession = nil
        #endif
        sessionAudioID = nil
        subtitleChoice = .automatic
        roomStart = nil
        avRoute = AVPlaybackRoute()
        if hasStarted && endState == .active {
            onProgressReport?(currentTimeMs, durationMs, "stopped")
        }
        hasStarted = false
        onProgressReport = nil
        onEnded = nil
        permitsAutoSkip = nil
        onAutoSkip = nil
        activeMarker = nil
        observedMarker = nil
        dismissedMarkers.removeAll()
        markerEnteredAt = nil
        autoSkipCountdown = nil
        currentTimeMs = 0
        durationMs = 0
        lastReportedMs = -1
        #if os(macOS) || os(iOS)
        mpvBackend.stop()
        usesMpvBackend = false
        #endif
        sleep = PlaybackSleepTimer()
        avPlayer.pause()
        avPlayer.replaceCurrentItem(with: nil)
        #if os(tvOS)
        TVAudioOutput.end(avPlayer)
        #endif
        isPlaying = false
        isBuffering = false
    }
}

// MARK: - Native Video Surface (libmpv OpenGL on macOS, AVPlayer on iOS/tvOS/fallback)

#if os(macOS)
struct MpvVideoSurfaceView: NSViewRepresentable {
    let mpvLayer: MpvOpenGLLayer

    func makeNSView(context: Context) -> MpvHostNSView {
        MpvHostNSView(mpvLayer: mpvLayer)
    }

    func updateNSView(_ nsView: MpvHostNSView, context: Context) {
        nsView.mpvLayer.setNeedsDisplay()
    }
}

struct NativeVideoSurfaceView: NSViewRepresentable {
    let player: AVPlayer
    let zoom: Double

    func makeNSView(context: Context) -> AVPlayerView {
        let view = AVPlayerView()
        view.player = player
        view.controlsStyle = .none
        view.videoGravity = .resizeAspect
        view.allowsPictureInPicturePlayback = true
        view.wantsLayer = true
        view.layer?.backgroundColor = NSColor.black.cgColor
        return view
    }

    func updateNSView(_ nsView: AVPlayerView, context: Context) {
        nsView.player = player
        if let layer = nsView.layer {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            layer.sublayerTransform = abs(zoom - 1.0) > 0.005
                ? CATransform3DMakeScale(zoom, zoom, 1)
                : CATransform3DIdentity
            CATransaction.commit()
        }
    }
}
#else
#if os(iOS)
@MainActor
final class PictureInPictureState: NSObject, ObservableObject, @MainActor AVPictureInPictureControllerDelegate {
    @Published private(set) var presenting = false
    @Published private(set) var starting = false
    private var controller: AVPictureInPictureController?
    private weak var engine: VideoPlayerEngine?
    private var request: Task<Void, Never>?

    func attach(_ layer: AVPlayerLayer, automatic: Bool) {
        guard AVPictureInPictureController.isPictureInPictureSupported() else { return }
        if controller?.playerLayer !== layer {
            controller?.delegate = nil
            controller = AVPictureInPictureController(playerLayer: layer)
            controller?.delegate = self
        }
        controller?.canStartPictureInPictureAutomaticallyFromInline = automatic
    }

    func start(_ engine: VideoPlayerEngine) {
        guard !starting, !presenting else { return }
        guard AVPictureInPictureController.isPictureInPictureSupported(),
              engine.preparePictureInPicture() else {
            engine.showToast("Picture in Picture is unavailable. Use the mini player instead.")
            return
        }
        self.engine = engine
        starting = true
        request = Task { [weak self, weak engine] in
            for _ in 0..<150 {
                guard let self, let engine, !Task.isCancelled else { return }
                if engine.usesMpvBackend || engine.playbackError != nil { break }
                if let controller = self.controller, !engine.isBuffering, controller.isPictureInPicturePossible {
                    controller.startPictureInPicture()
                    // Readiness can change while handing off to the system.
                    // Recover the inline stream even if no callback arrives.
                    do { try await Task.sleep(for: .seconds(5)) } catch { return }
                    if self.starting && !controller.isPictureInPictureActive {
                        self.finish(failed: true)
                    }
                    return
                }
                do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            }
            self?.finish(failed: true)
        }
    }

    func invalidate() {
        request?.cancel()
        starting = false
        presenting = false
        controller?.delegate = nil
        controller?.stopPictureInPicture()
        controller = nil
        engine = nil
    }

    private func finish(failed: Bool) {
        request?.cancel()
        starting = false
        presenting = false
        engine?.finishPictureInPicture()
        if failed { engine?.showToast("Picture in Picture unavailable. Playback continues here.") }
        engine = nil
    }

    func pictureInPictureControllerWillStartPictureInPicture(_ controller: AVPictureInPictureController) {
        presenting = true
    }

    func pictureInPictureControllerDidStartPictureInPicture(_ controller: AVPictureInPictureController) {
        request?.cancel()
        starting = false
        presenting = true
    }

    func pictureInPictureController(_ controller: AVPictureInPictureController,
                                    failedToStartPictureInPictureWithError error: Error) {
        finish(failed: true)
    }

    func pictureInPictureControllerDidStopPictureInPicture(_ controller: AVPictureInPictureController) {
        finish(failed: false)
    }

    func pictureInPictureController(_ controller: AVPictureInPictureController,
                                    restoreUserInterfaceForPictureInPictureStopWithCompletionHandler handler: @escaping (Bool) -> Void) {
        handler(controller.playerLayer.superlayer != nil)
    }
}

struct NativeVideoSurfaceView: UIViewRepresentable {
    let pip: PictureInPictureState
    let automaticPiP: Bool
    let player: AVPlayer
    let fit: VideoFit

    final class Surface: UIView {
        override class var layerClass: AnyClass { AVPlayerLayer.self }
    }

    func makeUIView(context: Context) -> Surface { Surface() }

    func updateUIView(_ view: Surface, context: Context) {
        guard let layer = view.layer as? AVPlayerLayer else { return }
        if layer.player !== player { layer.player = player }
        switch fit {
        case .fit: layer.videoGravity = .resizeAspect
        case .fill: layer.videoGravity = .resizeAspectFill
        case .stretch: layer.videoGravity = .resize
        }
        pip.attach(layer, automatic: automaticPiP)
    }
}
#else
struct NativeVideoSurfaceView: UIViewControllerRepresentable {
    let player: AVPlayer
    let fit: VideoFit
    let refreshRateMatching: Bool

    func makeUIViewController(context: Context) -> AVPlayerViewController {
        let vc = AVPlayerViewController()
        // Set before attaching the player. AVKit clears the display request at dismissal.
        vc.appliesPreferredDisplayCriteriaAutomatically = refreshRateMatching
        vc.player = player
        // Cinlum owns transport, tracks and Watch Together controls.
        vc.showsPlaybackControls = false
        vc.view.backgroundColor = .black
        return vc
    }

    func updateUIViewController(_ uiViewController: AVPlayerViewController, context: Context) {
        if uiViewController.appliesPreferredDisplayCriteriaAutomatically != refreshRateMatching {
            uiViewController.appliesPreferredDisplayCriteriaAutomatically = refreshRateMatching
        }
        uiViewController.player = player
        switch fit {
        case .fit: uiViewController.videoGravity = .resizeAspect
        case .fill: uiViewController.videoGravity = .resizeAspectFill
        case .stretch: uiViewController.videoGravity = .resize
        }
    }
}
#endif
#endif
