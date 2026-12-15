#if os(macOS)
import AppKit
import CoreVideo
import Foundation
import OpenGL.GL3
import QuartzCore

// MARK: - libmpv C ABI definitions (matches mpv/client.h, render.h, render_gl.h)

private struct MpvEvent {
    let id: Int32
    let error: Int32
    let reply: UInt64
    let data: UnsafeRawPointer?
}

private struct MpvRenderParam {
    var type: Int32
    var data: UnsafeMutableRawPointer?
}

private typealias MpvGetProcAddressFn = @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> UnsafeMutableRawPointer?

private struct MpvOpenGLInitParams {
    var get_proc_address: MpvGetProcAddressFn?
    var get_proc_address_ctx: UnsafeMutableRawPointer?
}

private struct MpvOpenGLFbo {
    var fbo: Int32
    var w: Int32
    var h: Int32
    var internal_format: Int32
}

private typealias MpvRenderUpdateFn = @convention(c) (UnsafeMutableRawPointer?) -> Void

private enum MpvFormat {
    static let string: Int32 = 1
    static let flag: Int32 = 3
    static let int64: Int32 = 4
    static let double: Int32 = 5
}

private enum MpvRenderParamType {
    static let invalid: Int32 = 0
    static let apiType: Int32 = 1
    static let openglInitParams: Int32 = 2
    static let openglFbo: Int32 = 3
    static let flipY: Int32 = 4
}

/// Dynamically loaded libmpv function table (no compile-time dylib dependency).
final class LibMpvLoader {
    static let shared = LibMpvLoader()

    let isAvailable: Bool
    private let handle: UnsafeMutableRawPointer?

    let mpv_wait_event: (@convention(c) (OpaquePointer, Double) -> UnsafeRawPointer?)?
    let mpv_create: (@convention(c) () -> OpaquePointer?)?
    let mpv_initialize: (@convention(c) (OpaquePointer) -> Int32)?
    let mpv_terminate_destroy: (@convention(c) (OpaquePointer) -> Void)?
    let mpv_set_option_string: (@convention(c) (OpaquePointer, UnsafePointer<CChar>, UnsafePointer<CChar>) -> Int32)?
    let mpv_command: (@convention(c) (OpaquePointer, UnsafePointer<UnsafePointer<CChar>?>) -> Int32)?
    let mpv_command_async: (@convention(c) (OpaquePointer, UInt64, UnsafePointer<UnsafePointer<CChar>?>) -> Int32)?
    let mpv_set_property: (@convention(c) (OpaquePointer, UnsafePointer<CChar>, Int32, UnsafeMutableRawPointer) -> Int32)?
    let mpv_set_property_string: (@convention(c) (OpaquePointer, UnsafePointer<CChar>, UnsafePointer<CChar>) -> Int32)?
    let mpv_get_property: (@convention(c) (OpaquePointer, UnsafePointer<CChar>, Int32, UnsafeMutableRawPointer) -> Int32)?
    let mpv_get_property_string: (@convention(c) (OpaquePointer, UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?)?
    let mpv_free: (@convention(c) (UnsafeMutableRawPointer?) -> Void)?

    fileprivate let mpv_render_context_create: (@convention(c) (UnsafeMutablePointer<OpaquePointer?>, OpaquePointer, UnsafeMutableRawPointer?) -> Int32)?
    fileprivate let mpv_render_context_set_update_callback: (@convention(c) (OpaquePointer, MpvRenderUpdateFn?, UnsafeMutableRawPointer?) -> Void)?
    fileprivate let mpv_render_context_update: (@convention(c) (OpaquePointer) -> UInt64)?
    fileprivate let mpv_render_context_render: (@convention(c) (OpaquePointer, UnsafeMutableRawPointer?) -> Int32)?
    fileprivate let mpv_render_context_free: (@convention(c) (OpaquePointer) -> Void)?

    private init() {
        var candidates = [
            "/opt/homebrew/opt/mpv/lib/libmpv.2.dylib",
            "/opt/homebrew/lib/libmpv.2.dylib",
            "/usr/local/opt/mpv/lib/libmpv.2.dylib",
            "/usr/local/lib/libmpv.2.dylib",
        ]
        if let fwDir = Bundle.main.privateFrameworksPath {
            candidates.insert("\(fwDir)/libmpv.2.dylib", at: 0)
        }

        var loaded: UnsafeMutableRawPointer?
        for path in candidates {
            if let h = dlopen(path, RTLD_NOW | RTLD_LOCAL) {
                loaded = h
                break
            }
        }
        self.handle = loaded

        func sym<T>(_ name: String) -> T? {
            guard let h = loaded, let ptr = dlsym(h, name) else { return nil }
            return unsafeBitCast(ptr, to: T.self)
        }

        self.mpv_wait_event = sym("mpv_wait_event")
        self.mpv_create = sym("mpv_create")
        self.mpv_initialize = sym("mpv_initialize")
        self.mpv_terminate_destroy = sym("mpv_terminate_destroy")
        self.mpv_set_option_string = sym("mpv_set_option_string")
        self.mpv_command = sym("mpv_command")
        self.mpv_command_async = sym("mpv_command_async")
        self.mpv_set_property = sym("mpv_set_property")
        self.mpv_set_property_string = sym("mpv_set_property_string")
        self.mpv_get_property = sym("mpv_get_property")
        self.mpv_get_property_string = sym("mpv_get_property_string")
        self.mpv_free = sym("mpv_free")
        self.mpv_render_context_create = sym("mpv_render_context_create")
        self.mpv_render_context_set_update_callback = sym("mpv_render_context_set_update_callback")
        self.mpv_render_context_update = sym("mpv_render_context_update")
        self.mpv_render_context_render = sym("mpv_render_context_render")
        self.mpv_render_context_free = sym("mpv_render_context_free")

        self.isAvailable = loaded != nil
            && self.mpv_wait_event != nil
            && self.mpv_command_async != nil
            && self.mpv_render_context_free != nil
            && self.mpv_render_context_set_update_callback != nil
            && self.mpv_create != nil
            && self.mpv_initialize != nil
            && self.mpv_render_context_create != nil
            && self.mpv_render_context_render != nil
    }
}

private let openGLFrameworkHandle: UnsafeMutableRawPointer? = dlopen(
    "/System/Library/Frameworks/OpenGL.framework/OpenGL",
    RTLD_LAZY | RTLD_LOCAL
)

private let mpvGLGetProcAddress: MpvGetProcAddressFn = { _, namePtr in
    guard let namePtr, let glHandle = openGLFrameworkHandle else { return nil }
    return dlsym(glHandle, namePtr)
}

private let mpvUpdateCallback: MpvRenderUpdateFn = { ctx in
    guard let ctx else { return }
    let layer = Unmanaged<MpvOpenGLLayer>.fromOpaque(ctx).takeUnretainedValue()
    layer.scheduleRedraw()
}

/// CoreAnimation OpenGL 3.2 Core layer that renders libmpv frames directly inside SwiftUI.
final class MpvOpenGLLayer: CAOpenGLLayer {
    private var mpvHandle: OpaquePointer?
    private var renderContext: OpaquePointer?
    private let renderLock = NSLock()
    private var glContext: CGLContextObj?
    // libmpv may request a redraw synchronously during registration or teardown.
    private let redrawLock = NSLock()
    enum RendererState { case waiting, ready, failed }
    private var state: RendererState = .waiting
    var rendererState: RendererState { renderLock.withLock { state } }
    private var hasPendingRedraw = false

    override init() {
        super.init()
        isAsynchronous = false
        isOpaque = true
        backgroundColor = NSColor.black.cgColor
        contentsScale = NSScreen.main?.backingScaleFactor ?? 2.0
    }

    override init(layer: Any) {
        super.init(layer: layer)
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
    }

    func attach(mpv: OpaquePointer) {
        renderLock.lock()
        state = .waiting
        self.mpvHandle = mpv
        renderLock.unlock()
        DispatchQueue.main.async { [weak self] in
            self?.setNeedsDisplay()
        }
    }

    func scheduleRedraw() {
        redrawLock.lock()
        let alreadyScheduled = hasPendingRedraw
        hasPendingRedraw = true
        redrawLock.unlock()
        if !alreadyScheduled {
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.redrawLock.lock()
                self.hasPendingRedraw = false
                self.redrawLock.unlock()
                self.setNeedsDisplay()
            }
        }
    }

    func teardown() {
        renderLock.lock()
        defer { renderLock.unlock() }
        mpvHandle = nil
        state = .waiting
        guard let rc = renderContext, let ctx = glContext else { return }
        let previous = CGLGetCurrentContext()
        CGLSetCurrentContext(ctx)
        LibMpvLoader.shared.mpv_render_context_set_update_callback?(rc, nil, nil)
        LibMpvLoader.shared.mpv_render_context_free?(rc)
        CGLSetCurrentContext(previous)
        CGLReleaseContext(ctx)
        glContext = nil
        renderContext = nil
    }

    override func copyCGLPixelFormat(forDisplayMask mask: UInt32) -> CGLPixelFormatObj {
        let attrs: [CGLPixelFormatAttribute] = [
            kCGLPFAOpenGLProfile, CGLPixelFormatAttribute(kCGLOGLPVersion_3_2_Core.rawValue),
            kCGLPFAAccelerated,
            kCGLPFADoubleBuffer,
            kCGLPFAAllowOfflineRenderers,
            CGLPixelFormatAttribute(0)
        ]
        var pix: CGLPixelFormatObj?
        var num: GLint = 0
        CGLChoosePixelFormat(attrs, &pix, &num)
        return pix ?? super.copyCGLPixelFormat(forDisplayMask: mask)
    }

    override func canDraw(
        inCGLContext ctx: CGLContextObj,
        pixelFormat pf: CGLPixelFormatObj,
        forLayerTime t: CFTimeInterval,
        displayTime ts: UnsafePointer<CVTimeStamp>?
    ) -> Bool {
        renderLock.lock()
        let hasMpv = mpvHandle != nil
        renderLock.unlock()
        return hasMpv
    }

    override func draw(
        inCGLContext ctx: CGLContextObj,
        pixelFormat pf: CGLPixelFormatObj,
        forLayerTime t: CFTimeInterval,
        displayTime ts: UnsafePointer<CVTimeStamp>?
    ) {
        let lib = LibMpvLoader.shared
        renderLock.lock()
        defer { renderLock.unlock() }
        guard state != .failed, glContext == nil || glContext == ctx,
              CGLSetCurrentContext(ctx) == kCGLNoError else { state = .failed; return }
        guard let mpv = mpvHandle else {
            glClearColor(0, 0, 0, 1)
            glClear(GLbitfield(GL_COLOR_BUFFER_BIT))
            return
        }

        if renderContext == nil {
            var apiStr = Array("opengl".utf8CString)
            var glParams = MpvOpenGLInitParams(
                get_proc_address: mpvGLGetProcAddress,
                get_proc_address_ctx: nil
            )
            var rc: OpaquePointer?
            let err: Int32 = apiStr.withUnsafeMutableBufferPointer { apiBuf in
                withUnsafeMutablePointer(to: &glParams) { glPtr in
                    var params = [
                        MpvRenderParam(type: MpvRenderParamType.apiType, data: UnsafeMutableRawPointer(apiBuf.baseAddress)),
                        MpvRenderParam(type: MpvRenderParamType.openglInitParams, data: UnsafeMutableRawPointer(glPtr)),
                        MpvRenderParam(type: MpvRenderParamType.invalid, data: nil)
                    ]
                    return params.withUnsafeMutableBytes { rawBuf in
                        lib.mpv_render_context_create?(&rc, mpv, rawBuf.baseAddress) ?? -1
                    }
                }
            }
            if err >= 0, let rc {
                glContext = CGLRetainContext(ctx)
                renderContext = rc
                lib.mpv_render_context_set_update_callback?(rc, mpvUpdateCallback, Unmanaged.passUnretained(self).toOpaque())
                state = .ready
            } else {
                state = .failed
                return
            }
        }

        guard let rc = renderContext else { return }
        _ = lib.mpv_render_context_update?(rc)

        var currentFbo: GLint = 0
        glGetIntegerv(GLenum(GL_FRAMEBUFFER_BINDING), &currentFbo)
        var viewport = [GLint](repeating: 0, count: 4)
        glGetIntegerv(GLenum(GL_VIEWPORT), &viewport)

        let width = max(1, viewport[2])
        let height = max(1, viewport[3])
        var fbo = MpvOpenGLFbo(fbo: currentFbo, w: width, h: height, internal_format: 0)
        var flipY: Int32 = 1

        withUnsafeMutablePointer(to: &fbo) { fboPtr in
            withUnsafeMutablePointer(to: &flipY) { flipPtr in
                var params = [
                    MpvRenderParam(type: MpvRenderParamType.openglFbo, data: UnsafeMutableRawPointer(fboPtr)),
                    MpvRenderParam(type: MpvRenderParamType.flipY, data: UnsafeMutableRawPointer(flipPtr)),
                    MpvRenderParam(type: MpvRenderParamType.invalid, data: nil)
                ]
                params.withUnsafeMutableBytes { rawBuf in
                    _ = lib.mpv_render_context_render?(rc, rawBuf.baseAddress)
                }
            }
        }

        glFlush()
    }
}

/// High-level controller wrapping a single libmpv playback instance + OpenGL layer.
final class MpvBackend {
    private let lib = LibMpvLoader.shared
    private var mpv: OpaquePointer?
    let glLayer = MpvOpenGLLayer()

    private var startupSeek = MpvStartupSeek()
    private var pendingURL: String?
    private var subtitle = MpvStartupSubtitle()
    private var started = ContinuousClock.now
    private(set) var ready = false

    var isActive: Bool { mpv != nil }

    func start(
        url: String,
        headers: [KeyValue],
        resumeMs: Int64,
        paused: Bool,
        settings: AppSettings,
        initialAudioOrdinal: Int? = nil,
        initialSubtitleOrdinal: Int? = nil
    ) -> Bool {
        stop()
        guard lib.isAvailable, let handle = lib.mpv_create?() else { return false }

        // Configure mpv before initialization
        let defaults = settings.playbackDefaults
        setOption(handle, "pause", paused ? "yes" : "no")
        setOption(handle, "speed", String(max(0.25, min(3, defaults.speed))))
        setOption(handle, "volume", String(min(1, max(0, defaults.volume)) * 100))
        setOption(handle, "audio-delay", String(Double(defaults.audioDelayMs) / 1000))
        setOption(handle, "sub-delay", String(Double(defaults.subtitleDelayMs) / 1000))
        setOption(handle, "video-zoom", String(log2(max(0.5, min(3, defaults.zoom)))))
        if let paths = AppleShaders.paths(for: settings.shaderPreset, compute: false), !paths.isEmpty {
            setOption(handle, "glsl-shaders", paths)
        }
        setOption(handle, "vo", "libmpv")
        setOption(handle, "hwdec", settings.hardwareDecoding ? "videotoolbox" : "no")
        setOption(handle, "hwdec-codecs", "all")
        for (name, value) in PlaybackOutput.videoOptions(hdr: settings.hdrEnabled) {
            setOption(handle, name, value)
        }
        setOption(handle, "keep-open", "yes")
        setOption(handle, "idle", "yes")
        setOption(handle, "cache", "yes")
        if let seconds = cacheAheadSeconds(target: settings.cacheAhead) {
            setOption(handle, "cache-secs", String(seconds))
        }
        setOption(handle, "demuxer-max-bytes", "150MiB")
        setOption(handle, "demuxer-max-back-bytes", "50MiB")
        // Full libass + embedded fonts support for Anime ASS/SSA and PGS/SRT/VobSub
        setOption(handle, "sub-auto", "fuzzy")
        setOption(handle, "sub-ass", "yes")
        setOption(handle, "embeddedfonts", "yes")
        setOption(handle, "sub-font-size", String(settings.subtitleFontSize))
        setOption(handle, "sub-color", settings.subtitleColorHex)
        setOption(handle, "ytdl", "no")
        setOption(handle, "terminal", "no")

        if let aid = initialAudioOrdinal {
            setOption(handle, "aid", String(aid + 1))
        }
        if let sid = initialSubtitleOrdinal {
            setOption(handle, "sid", String(sid + 1))
        } else {
            setOption(handle, "sid", "no")
        }

        let headers = PlaybackOutput.mpvHeaders(headers, stream: url)
        if !headers.isEmpty {
            let headerFields = headers.map { "\($0.key): \($0.value)" }.joined(separator: ",")
            setOption(handle, "http-header-fields", headerFields)
        }

        if settings.audioPassthrough {
            setOption(handle, "audio-spdif", "ac3,eac3,dts,dts-hd,truehd")
        }
        switch settings.audioChannelLimit {
        case .auto: break
        case .surround51: setOption(handle, "audio-channels", "5.1")
        case .stereo: setOption(handle, "audio-channels", "stereo")
        }
        if let filter = PlaybackOutput.audioFilter(stereo: settings.audioChannelLimit == .stereo,
            boost: settings.centerChannelBoost && !settings.audioPassthrough, normalize: settings.loudnessNormalization) {
            setOption(handle, "af", filter)
        }
        if resumeMs > 3000 {
            setOption(handle, "start", String(format: "%.3f", Double(resumeMs) / 1000.0))
        }

        guard (lib.mpv_initialize?(handle) ?? -1) >= 0 else {
            lib.mpv_terminate_destroy?(handle)
            return false
        }

        self.mpv = handle
        pendingURL = url
        started = .now
        glLayer.attach(mpv: handle)
        return true
    }

    // Only the main-thread poll submits commands. A delayed draw cannot start
    // a retired handle, and loadfile never runs before renderer registration.
    func failed() -> Bool {
        guard let mpv, glLayer.rendererState != .failed else { return true }
        if !ready, started.duration(to: .now) > .seconds(25) { return true }
        if let url = pendingURL, glLayer.rendererState == .ready {
            pendingURL = nil
            guard command(["loadfile", url, "replace"], reply: 1) else { return true }
        }
        while let raw = lib.mpv_wait_event?(mpv, 0) {
            let event = raw.load(as: MpvEvent.self)
            switch event.id {
            case 0: return false // MPV_EVENT_NONE
            case 1: return true // shutdown
            case 5: // command reply
                if event.reply == 1, event.error < 0 { return true }
                subtitle.finish(reply: event.reply, success: event.error >= 0, submit: command)
            case 7 where event.data?.load(as: Int32.self) == 4: return true // END_FILE_REASON_ERROR
            case 8: // file loaded
                ready = true
                if let seek = startupSeek.take() { command(seek) }
                subtitle.fileLoaded(submit: command)
            default: break
            }
        }
        return false
    }

    func selectSubtitle(_ selection: [String], completion: @escaping (Bool) -> Void) {
        subtitle.select(selection, submit: command, completion: completion)
    }

    private func setOption(_ handle: OpaquePointer, _ name: String, _ value: String) {
        _ = name.withCString { n in
            value.withCString { v in
                lib.mpv_set_option_string?(handle, n, v)
            }
        }
    }

    @discardableResult
    func command(_ args: [String], reply: UInt64 = 0) -> Bool {
        guard let mpv else { return false }
        if startupSeek.deferIfLoading(args, ready: ready) { return true }
        let cStrings = args.map { strdup($0) }
        defer { cStrings.forEach { free($0) } }
        var ptrs: [UnsafePointer<CChar>?] = cStrings.map { UnsafePointer($0) }
        ptrs.append(nil)
        return ptrs.withUnsafeBufferPointer { buf in
            (lib.mpv_command_async?(mpv, reply, buf.baseAddress!) ?? -1) >= 0
        }
    }

    func setFlag(_ name: String, _ value: Bool) {
        guard let mpv else { return }
        var flag: Int32 = value ? 1 : 0
        _ = name.withCString { n in
            lib.mpv_set_property?(mpv, n, MpvFormat.flag, &flag)
        }
    }

    func setDouble(_ name: String, _ value: Double) {
        guard let mpv else { return }
        var v = value
        _ = name.withCString { n in
            lib.mpv_set_property?(mpv, n, MpvFormat.double, &v)
        }
    }

    func setString(_ name: String, _ value: String) {
        guard let mpv else { return }
        _ = name.withCString { n in
            value.withCString { v in
                lib.mpv_set_property_string?(mpv, n, v)
            }
        }
    }

    func getDouble(_ name: String) -> Double? {
        guard let mpv else { return nil }
        var val: Double = 0
        let err = name.withCString { n in
            lib.mpv_get_property?(mpv, n, MpvFormat.double, &val) ?? -1
        }
        return err >= 0 ? val : nil
    }

    func getString(_ name: String) -> String? {
        guard let mpv, let value = name.withCString({ lib.mpv_get_property_string?(mpv, $0) }) else { return nil }
        defer { lib.mpv_free?(UnsafeMutableRawPointer(value)) }
        return String(cString: value)
    }

    func getFlag(_ name: String) -> Bool? {
        guard let mpv else { return nil }
        var val: Int32 = 0
        let err = name.withCString { n in
            lib.mpv_get_property?(mpv, n, MpvFormat.flag, &val) ?? -1
        }
        return err >= 0 ? (val != 0) : nil
    }

    func stop() {
        pendingURL = nil
        subtitle = MpvStartupSubtitle()
        startupSeek = MpvStartupSeek()
        ready = false
        glLayer.teardown()
        if let handle = mpv {
            mpv = nil
            DispatchQueue.global(qos: .userInitiated).async { [lib] in
                lib.mpv_terminate_destroy?(handle)
            }
        }
    }

    deinit {
        stop()
    }
}

/// NSView hosting MpvOpenGLLayer inside SwiftUI with live resize & scale support.
final class MpvHostNSView: NSView {
    let mpvLayer: MpvOpenGLLayer

    init(mpvLayer: MpvOpenGLLayer) {
        self.mpvLayer = mpvLayer
        super.init(frame: .zero)
        wantsLayer = true
        layer = mpvLayer
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func layout() {
        super.layout()
        mpvLayer.contentsScale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
        mpvLayer.frame = bounds
        mpvLayer.setNeedsDisplay()
    }
}
#endif
