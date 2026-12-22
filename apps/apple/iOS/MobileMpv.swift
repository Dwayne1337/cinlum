import Libmpv
import SwiftUI
import UIKit

/// A layer belongs to exactly one mpv handle until its render thread exits.
final class MobileMpv {
    private var handle: OpaquePointer?
    private(set) var layer = CAMetalLayer()
    private var started = ContinuousClock.now
    private var flags = [String: Bool]()
    private var numbers = [String: Double]()
    private var strings = [String: String]()
    private var shaderPreset = "none"
    private(set) var chapters = [Chapter]()
    private(set) var ready = false
    private var expectsAudio = false
    private var subtitle = MpvStartupSubtitle()
    private var pendingDrawable: CGSize?
    private var requestedDrawable: CGSize?

    func start(session: PlaybackSessionInfo, settings: AppSettings, muted: Bool, paused: Bool,
               startMs: Int64, audioOnly: Bool = false) -> Bool {
        stop()
        guard let url = URL(string: session.streamUrl),
              ["http", "https", "file"].contains(url.scheme?.lowercased() ?? ""),
              let mpv = mpv_create() else { return false }
        handle = mpv
        started = .now
        ready = false
        expectsAudio = audioOnly || !session.audioStreams.isEmpty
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
        if let seconds = cacheAheadSeconds(target: settings.cacheAhead) {
            option("cache", "yes")
            option("cache-secs", String(seconds))
        }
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
        if startMs > 0 {
            option("start", String(Double(startMs) / 1000))
        }
        option("speed", String(max(0.25, min(3, settings.playbackDefaults.speed))))
        for (name, value) in PlaybackOutput.trackOptions(audio: session.audioStreams, audioOnly: audioOnly,
                                                         audioDelayMs: settings.playbackDefaults.audioDelayMs) {
            option(name, value)
        }
        if !audioOnly {
            layer = CAMetalLayer()
            layer.frame = CGRect(x: 0, y: 0, width: 640, height: 360)
            layer.framebufferOnly = true
            layer.backgroundColor = UIColor.black.cgColor
            var pointer = Int64(Int(bitPattern: Unmanaged.passUnretained(layer).toOpaque()))
            mpv_set_option(mpv, "wid", MPV_FORMAT_INT64, &pointer)
            shaderPreset = settings.shaderPreset
            let initial = AppleShaders.mobilePreset(shaderPreset, inputGamma: nil)
            if let paths = AppleShaders.paths(for: initial, compute: true), !paths.isEmpty {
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
            option("sub-delay", String(Double(settings.playbackDefaults.subtitleDelayMs) / 1000))
            let subs = session.subtitleStreams.filter { !$0.isExternal }
            option("sid", subs.firstIndex(where: { $0.isSelected }).map { String($0 + 1) } ?? "no")
        }
        // Both adapters supply authenticated part URLs. Do not send server
        // headers globally to subsequent subtitle or playlist origins.
        guard mpv_initialize(mpv) == 0 else { stop(); return false }
        for key in ["vo-configured", "pause", "paused-for-cache", "core-idle", "eof-reached"] {
            mpv_observe_property(mpv, 0, key, MPV_FORMAT_FLAG)
        }
        for key in ["time-pos", "duration", "audio-params/samplerate", "video-params/w", "video-params/h",
                    "video-params/aspect", "video-params/rotate", "osd-width", "osd-height"] {
            mpv_observe_property(mpv, 0, key, MPV_FORMAT_DOUBLE)
        }
        for key in ["current-ao", "video-params/gamma"] {
            mpv_observe_property(mpv, 0, key, MPV_FORMAT_STRING)
        }
        mpv_observe_property(mpv, 0, "chapter-list", MPV_FORMAT_NODE)
        guard command(["loadfile", url.isFileURL ? url.path : session.streamUrl], reply: 1) else {
            stop()
            return false
        }
        return true
    }

    /// Read events without blocking the main thread. A broken decoder or
    /// missing first frame must yield to the server's compatibility stream.
    func failed(video: Bool) -> Bool {
        guard let handle else { return true }
        for _ in 0..<128 {
            guard let event = mpv_wait_event(handle, 0), event.pointee.event_id != MPV_EVENT_NONE else { break }
            switch event.pointee.event_id {
            case MPV_EVENT_PROPERTY_CHANGE:
                if let data = event.pointee.data { receive(data.load(as: mpv_event_property.self)) }
            case MPV_EVENT_FILE_LOADED:
                subtitle.fileLoaded(submit: command)
            case MPV_EVENT_COMMAND_REPLY:
                let reply = event.pointee.reply_userdata
                if reply == 1, event.pointee.error < 0 { return true }
                subtitle.finish(reply: reply, success: event.pointee.error >= 0, submit: command)
            case MPV_EVENT_END_FILE:
                if let data = event.pointee.data?.assumingMemoryBound(to: mpv_event_end_file.self),
                   data.pointee.reason == MPV_END_FILE_REASON_ERROR { return true }
            case MPV_EVENT_SHUTDOWN: return true
            default: break
            }
        }
        if ready {
            if video { updateVideoOutput() }
            return false
        }
        if (!video || getFlag("vo-configured") == true),
           (!expectsAudio || getDouble("audio-params/samplerate") != nil),
           getDouble("time-pos") != nil {
            ready = true
            return false
        }
        return started.duration(to: .now) > .seconds(15)
    }

    // MoltenVK can keep the old swapchain after UIKit resizes the layer.
    // Wait for two polls at the same size to skip intermediate layout frames.
    private func updateVideoOutput() {
        let size = layer.drawableSize
        guard layer.superlayer != nil, size.width > 1, size.height > 1,
              let width = numbers["osd-width"], let height = numbers["osd-height"],
              width > 0, height > 0, size != CGSize(width: width, height: height) else {
            pendingDrawable = nil
            return
        }
        guard pendingDrawable == size else {
            pendingDrawable = size
            return
        }
        guard requestedDrawable != size else { return }
        // Re-setting an identical vo is a no-op. A distinct label reconfigures
        // gpu-next without reloading the file or changing the selected tracks.
        if command(["set", "vo", "@surface-\(Int(size.width))x\(Int(size.height)):gpu-next"]) {
            requestedDrawable = size
        }
    }

    func selectSubtitle(_ selection: [String], completion: @escaping (Bool) -> Void) {
        subtitle.select(selection, submit: command, completion: completion)
    }

    @discardableResult
    func command(_ args: [String], reply: UInt64 = 0) -> Bool {
        guard let handle else { return false }
        let strings = args.map { strdup($0) }
        defer { strings.forEach { free($0) } }
        var values: [UnsafePointer<CChar>?] = strings.map { $0.map { UnsafePointer($0) } }
        values.append(nil)
        return mpv_command_async(handle, reply, &values) >= 0
    }
    func setString(_ name: String, _ value: String) {
        command(["set", name, value])
    }
    func setDouble(_ name: String, _ value: Double) { setString(name, String(value)) }
    func setFlag(_ name: String, _ value: Bool) { setString(name, value ? "yes" : "no") }

    @discardableResult
    func setShaderPreset(_ preset: String) -> Bool {
        shaderPreset = preset
        let effective = AppleShaders.mobilePreset(preset, inputGamma: strings["video-params/gamma"])
        let paths = AppleShaders.paths(for: effective, compute: true)
        setString("glsl-shaders", paths ?? "")
        return paths != nil
    }

    func getString(_ name: String) -> String? { strings[name] }
    func getDouble(_ name: String) -> Double? { numbers[name] }
    func getFlag(_ name: String) -> Bool? { flags[name] }

    // Property storage belongs to mpv only until the next event is read.
    private func receive(_ property: mpv_event_property) {
        let name = String(cString: property.name)
        switch property.format {
        case MPV_FORMAT_DOUBLE:
            let value = property.data.load(as: Double.self)
            numbers[name] = value.isFinite ? value : nil
        case MPV_FORMAT_FLAG:
            flags[name] = property.data.load(as: Int32.self) != 0
        case MPV_FORMAT_STRING:
            strings[name] = String(cString: property.data.load(as: UnsafePointer<CChar>.self))
        case MPV_FORMAT_NODE:
            if name == "chapter-list" { chapters = Self.decodeChapters(property.data.load(as: mpv_node.self)) }
        default:
            numbers[name] = nil
            flags[name] = nil
            strings[name] = nil
            if name == "chapter-list" { chapters = [] }
        }
        if name == "video-params/gamma", shaderPreset == "nvscaler" {
            setShaderPreset(shaderPreset)
        }
    }

    private static func decodeChapters(_ node: mpv_node) -> [Chapter] {
        guard node.format == MPV_FORMAT_NODE_ARRAY, let list = node.u.list?.pointee,
              (1...1000).contains(list.num) else { return [] }
        return (0..<Int(list.num)).compactMap { index in
            let entry = list.values[index]
            guard entry.format == MPV_FORMAT_NODE_MAP, let fields = entry.u.list?.pointee else { return nil }
            var title = ""
            var time: Double?
            for field in 0..<Int(fields.num) {
                let value = fields.values[field]
                guard let key = fields.keys[field] else { continue }
                switch String(cString: key) {
                case "title" where value.format == MPV_FORMAT_STRING: title = String(cString: value.u.string)
                case "time" where value.format == MPV_FORMAT_DOUBLE: time = value.u.double_
                default: break
                }
            }
            guard let time, time >= 0, time * 1000 < Double(Int64.max) else { return nil }
            return Chapter(id: "embedded-\(index)", title: title, startMs: Int64(time * 1000), endMs: 0, thumbUrl: nil)
        }
    }

    func fit(_ mode: VideoFit) {
        setFlag("keepaspect", mode != .stretch)
        setDouble("panscan", mode == .fill ? 1 : 0)
    }

    func stop() {
        guard let mpv = handle else { return }
        setFlag("pause", true)
        handle = nil
        subtitle = MpvStartupSubtitle()
        ready = false
        pendingDrawable = nil
        requestedDrawable = nil
        flags.removeAll()
        numbers.removeAll()
        strings.removeAll()
        chapters = []
        shaderPreset = "none"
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
