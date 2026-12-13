import Libmpv
import SwiftUI
import UIKit

/// A layer belongs to exactly one mpv handle until its render thread exits.
final class MobileMpv {
    private var handle: OpaquePointer?
    private(set) var layer = CAMetalLayer()
    private var started = Date()
    private(set) var ready = false
    private var expectsAudio = false
    private var externalSubtitle: String?

    func start(session: PlaybackSessionInfo, settings: AppSettings, muted: Bool, paused: Bool,
               audioOnly: Bool = false) -> Bool {
        stop()
        guard let url = URL(string: session.streamUrl),
              ["http", "https", "file"].contains(url.scheme?.lowercased() ?? ""),
              let mpv = mpv_create() else { return false }
        handle = mpv
        started = Date()
        ready = false
        expectsAudio = audioOnly || !session.audioStreams.isEmpty
        externalSubtitle = session.subtitleStreams.first { $0.isSelected && $0.isExternal }?.externalUrl
        func option(_ name: String, _ value: String) {
            mpv_set_option_string(mpv, name, value)
        }
        option("config", "no")
        option("terminal", "no")
        option("ytdl", "no")
        option("load-unsafe-playlists", "no")
        option("sub-auto", "no")
        option("audio-file-auto", "no")
        option("network-timeout", "12")
        option("demuxer-max-bytes", "64MiB")
        option("demuxer-max-back-bytes", "12MiB")
        option("pause", paused ? "yes" : "no")
        option("mute", muted ? "yes" : "no")
        option("volume", String(min(1, max(0, settings.playbackDefaults.volume)) * 100))
        option("keep-open", "yes")
        if settings.audioChannelLimit == .stereo { option("audio-channels", "stereo") }
        if settings.audioChannelLimit == .surround51 { option("audio-channels", "5.1") }
        if let filter = PlaybackOutput.audioFilter(stereo: settings.audioChannelLimit == .stereo,
            boost: settings.centerChannelBoost, normalize: settings.loudnessNormalization) {
            option("af", filter)
        }
        if session.resumePositionMs > 3000 {
            option("start", String(Double(session.resumePositionMs) / 1000))
        }
        option("speed", String(max(0.25, min(3, settings.playbackDefaults.speed))))
        if audioOnly {
            option("vid", "no")
        } else {
            layer = CAMetalLayer()
            layer.frame = CGRect(x: 0, y: 0, width: 640, height: 360)
            layer.framebufferOnly = true
            layer.backgroundColor = UIColor.black.cgColor
            var pointer = Int64(Int(bitPattern: Unmanaged.passUnretained(layer).toOpaque()))
            mpv_set_option(mpv, "wid", MPV_FORMAT_INT64, &pointer)
            if let paths = AppleShaders.paths(for: settings.shaderPreset, compute: true), !paths.isEmpty {
                option("glsl-shaders", paths)
            }
            option("vo", "gpu-next")
            if !settings.hdrEnabled {
                for (name, value) in PlaybackOutput.videoOptions(hdr: false) { option(name, value) }
            }
            option("gpu-api", "vulkan")
            option("gpu-context", "moltenvk")
            option("hwdec", settings.hardwareDecoding ? "videotoolbox" : "no")
            option("sub-font-size", String(settings.subtitleFontSize))
            option("sub-pos", String(settings.playbackDefaults.subtitlePosition))
            option("audio-delay", String(Double(settings.playbackDefaults.audioDelayMs) / 1000))
            option("sub-delay", String(Double(settings.playbackDefaults.subtitleDelayMs) / 1000))
            let embedded = session.audioStreams.filter { !$0.isExternal }
            if let i = embedded.firstIndex(where: { $0.isSelected }) { option("aid", String(i + 1)) }
            let subs = session.subtitleStreams.filter { !$0.isExternal }
            option("sid", subs.firstIndex(where: { $0.isSelected }).map { String($0 + 1) } ?? "no")
        }
        // Both adapters supply authenticated part URLs. Do not send server
        // headers globally to subsequent subtitle or playlist origins.
        guard mpv_initialize(mpv) == 0 else { stop(); return false }
        command(["loadfile", url.isFileURL ? url.path : session.streamUrl])
        return true
    }

    /// Read events without blocking the main thread. A broken decoder or
    /// missing first frame must yield to the server's compatibility stream.
    func failed(video: Bool) -> Bool {
        guard let handle else { return true }
        while let event = mpv_wait_event(handle, 0), event.pointee.event_id != MPV_EVENT_NONE {
            switch event.pointee.event_id {
            case MPV_EVENT_FILE_LOADED:
                if let externalSubtitle { command(["sub-add", externalSubtitle, "select"]) }
            case MPV_EVENT_END_FILE:
                if let data = event.pointee.data?.assumingMemoryBound(to: mpv_event_end_file.self),
                   data.pointee.reason == MPV_END_FILE_REASON_ERROR { return true }
            case MPV_EVENT_SHUTDOWN: return true
            default: break
            }
        }
        if ready { return false }
        if (!video || getFlag("vo-configured") == true),
           (!expectsAudio || getDouble("audio-params/samplerate") != nil),
           getDouble("time-pos") != nil {
            ready = true
            return false
        }
        return Date().timeIntervalSince(started) > 15
    }

    func command(_ args: [String]) {
        guard let handle else { return }
        let strings = args.map { strdup($0) }
        defer { strings.forEach { free($0) } }
        var values: [UnsafePointer<CChar>?] = strings.map { $0.map { UnsafePointer($0) } }
        values.append(nil)
        mpv_command_async(handle, 0, &values)
    }
    func setString(_ name: String, _ value: String) {
        if let handle { mpv_set_property_string(handle, name, value) }
    }
    func setDouble(_ name: String, _ value: Double) { setString(name, String(value)) }
    func setFlag(_ name: String, _ value: Bool) { setString(name, value ? "yes" : "no") }
    func getString(_ name: String) -> String? {
        guard let handle, let value = mpv_get_property_string(handle, name) else { return nil }
        defer { mpv_free(value) }
        return String(cString: value)
    }
    func getDouble(_ name: String) -> Double? {
        var value = 0.0
        guard let handle, mpv_get_property(handle, name, MPV_FORMAT_DOUBLE, &value) >= 0,
              value.isFinite else { return nil }
        return value
    }
    func getFlag(_ name: String) -> Bool? {
        var value: Int32 = 0
        guard let handle, mpv_get_property(handle, name, MPV_FORMAT_FLAG, &value) >= 0 else { return nil }
        return value != 0
    }

    func fit(_ mode: VideoFit) {
        setFlag("keepaspect", mode != .stretch)
        setDouble("panscan", mode == .fill ? 1 : 0)
    }

    func stop() {
        guard let mpv = handle else { return }
        handle = nil
        mpv_set_property_string(mpv, "pause", "yes")
        // Shutdown can wait on a network read. Transfer sole ownership to
        // the cleanup queue and retain the drawable until teardown finishes.
        let address = Int(bitPattern: mpv)
        DispatchQueue.global(qos: .userInitiated).async { [layer] in
            mpv_terminate_destroy(OpaquePointer(bitPattern: address))
            withExtendedLifetime(layer) {}
        }
    }

    deinit { stop() }
}

struct MobileVideoSurface: UIViewRepresentable {
    let layer: CAMetalLayer
    func makeUIView(context: Context) -> Surface { Surface() }
    func updateUIView(_ view: Surface, context: Context) {
        guard view.video !== layer else { return }
        view.video?.removeFromSuperlayer()
        view.video = layer
        view.layer.addSublayer(layer)
        view.setNeedsLayout()
    }

    final class Surface: UIView {
        var video: CAMetalLayer?
        override func layoutSubviews() {
            super.layoutSubviews()
            guard bounds.width > 1, bounds.height > 1, let video else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            video.contentsScale = traitCollection.displayScale
            video.frame = bounds
            CATransaction.commit()
        }
    }
}
