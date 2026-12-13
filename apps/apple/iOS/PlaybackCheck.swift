#if CINLUM_PLAYBACK_CHECK
import AVFoundation
import SwiftUI

/// Opt-in, signed-device playback test. Never log names, URLs or credentials.
/// Exercise real library versions without updating the server's watch state.
struct PlaybackCheck: View {
    @State private var status = "Reading library formats…"
    @StateObject private var player = VideoPlayerEngine()
    @State private var layer = AVPlayerLayer()
    @EnvironmentObject private var state: AppState
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 20) {
            Text("Playback check").font(.title.bold())
            Text(status).monospacedDigit()
            if player.usesMpvBackend && !player.audioOnly {
                MobileVideoSurface(layer: player.mpvBackend.layer).frame(width: 256, height: 144)
            }
            Text("Muted • Watch progress disabled").foregroundStyle(.secondary)
            Button("Stop") { dismiss() }
        }
        .task {
            UIApplication.shared.isIdleTimerDisabled = true
            defer {
                player.stop()
                UIApplication.shared.isIdleTimerDisabled = false
            }
            await run()
        }
    }

    private struct Sample: Codable {
        let server: String
        let item: String
        let version: String?
        let audioOnly: Bool
        let hasAudio: Bool
    }

    private final class Page: NSObject, XMLParserDelegate {
        var count = 0, total = 0
        var item: [String: String] = [:]
        var media: [([String: String], [String: String])] = []
        func parser(_ parser: XMLParser, didStartElement name: String, namespaceURI: String?,
                    qualifiedName: String?, attributes: [String: String]) {
            switch name {
            case "MediaContainer": total = Int(attributes["totalSize"] ?? "") ?? 0
            case "Video", "Track": item = attributes; count += 1
            case "Media": media.append((item, attributes))
            default: break
            }
        }
    }

    private func log(_ message: String) {
        print("FORMAT " + message)
        fflush(stdout)
    }

    private func readPage(_ server: ServerConnection, section: String, type: Int, offset: Int, limit: Int) async throws -> Page {
        guard var url = URL(string: server.baseUrl) else { throw URLError(.badURL) }
        url.append(path: "library/sections/\(section)/all")
        url.append(queryItems: [
            URLQueryItem(name: "type", value: String(type)),
            URLQueryItem(name: "excludeFields", value: "summary,tagline"),
            URLQueryItem(name: "X-Plex-Container-Start", value: String(offset)),
            URLQueryItem(name: "X-Plex-Container-Size", value: String(limit))
        ])
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 30)
        request.setValue("application/xml", forHTTPHeaderField: "Accept")
        request.setValue(server.accessToken, forHTTPHeaderField: "X-Plex-Token")
        let (data, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
        let page = Page()
        let parser = XMLParser(data: data)
        parser.delegate = page
        guard parser.parse(), parser.parserError == nil else { throw URLError(.cannotParseResponse) }
        return page
    }

    private typealias Samples = [String: [Sample]]
    private func inventory() async throws -> Samples {
        var samples = Samples()
        var total = 0
        let libraries = try await state.engine.getLibraries()
        let servers = try state.engine.listServers()
        let filter = ProcessInfo.processInfo.environment["CINLUM_CHECK_TITLE"]
        for server in servers where server.serverType == .plex {
            for library in libraries where library.serverId == server.id {
                let type: Int
                switch library.kind {
                case .movies, .homeVideos: type = 1
                case .shows: type = 4
                case .music: type = 10
                default: continue
                }
                var offset = 0, limit = 500
                while !Task.isCancelled {
                    do {
                        let page = try await readPage(server, section: library.id, type: type, offset: offset, limit: limit)
                        for (item, media) in page.media {
                            guard let id = item["ratingKey"] else { continue }
                            let key = ["container", "videoCodec", "audioCodec"].map { media[$0]?.lowercased() ?? "-" }.joined(separator: "/")
                            let sample = Sample(server: server.id, item: id, version: media["id"], audioOnly: type == 10, hasAudio: media["audioCodec"] != nil)
                            if samples[key, default: []].count < 3 { samples[key, default: []].append(sample) }
                            if let filter, type == 1, item["title"]?.localizedCaseInsensitiveContains(filter) == true {
                                samples["selected/" + key, default: []].append(sample)
                            }
                        }
                        offset += page.count
                        status = "Scanned \(total + offset) items"
                        if page.count == 0 || offset >= page.total { break }
                        limit = 500
                    } catch {
                        if limit == 1 {
                            log("unreadable item at \(offset)")
                            offset += 1
                            limit = 500
                        } else { limit = max(1, limit / 10) }
                        if !(error is URLError) || (error as? URLError)?.code != .cannotParseResponse { throw error }
                    }
                }
                total += offset
                log("library=\(library.kind) count=\(offset)")
            }
        }
        log("total=\(total) combinations=\(samples.count)")
        return samples
    }

    /// Exercise the same cross-library choices as the detail screen, including
    /// duplicate codec combinations that the bulk format scan groups together.
    @MainActor private func checkTitleVersions() async throws {
        guard let query = ProcessInfo.processInfo.environment["CINLUM_CHECK_TITLE"], !query.isEmpty else {
            log("title required")
            return
        }
        let movies = try await state.engine.searchAllServers(query: query).movies
            .filter { $0.title.localizedCaseInsensitiveContains(query) }
        guard movies.count == 1, let movie = movies.first else {
            log("expected one movie, found \(movies.count)")
            return
        }
        let primary = try await state.engine.getMediaDetail(serverId: movie.serverId, itemId: movie.id)
        let copies = await PlaybackVersion.otherCopies(of: primary.item, preview: movie, engine: state.engine)
        let choices = PlaybackVersion.choices(for: [primary] + copies.details)
        log("sources=\(1 + copies.details.count) versions=\(choices.count)")
        var passed = 0
        for (index, choice) in choices.enumerated() {
            if Task.isCancelled { return }
            let v = choice.version
            let video = v.streams.first { $0.kind == .video }
            let key = "\(index + 1) \(video?.width ?? 0)x\(video?.height ?? 0) \(v.videoCodec ?? "-")/\(v.audioCodec ?? "-")"
            status = key
            let sample = Sample(server: choice.id.server, item: choice.id.item, version: choice.id.version,
                                audioOnly: false, hasAudio: v.audioCodec != nil)
            if await check(sample, key) { passed += 1 }
        }
        status = "Passed \(passed) of \(choices.count) versions"
        log("complete \(passed)/\(choices.count)")
    }

    @MainActor private func run() async {
        let url = URL.temporaryDirectory.appending(path: "format-test-cases.json")
        let samples: Samples
        do {
            if CommandLine.arguments.contains("--title-versions") {
                try await checkTitleVersions()
                return
            } else if CommandLine.arguments.contains("--clear-cases") {
                try FileManager.default.removeItem(at: url)
                log("removed cases")
                return
            } else if CommandLine.arguments.contains("--local-audio") {
                var files = Samples()
                for ext in ["dts", "ac3", "eac3", "m4a", "wav", "flac", "opus", "mp3"] {
                    if let file = Bundle.main.url(forResource: "CinlumCheck", withExtension: ext) {
                        files[ext] = [Sample(server: "", item: file.absoluteString, version: nil,
                                             audioOnly: true, hasAudio: true)]
                    }
                }
                samples = files
            } else if CommandLine.arguments.contains("--reuse-cases") {
                samples = try JSONDecoder().decode(Samples.self, from: Data(contentsOf: url))
            } else {
                samples = try await inventory()
                if Task.isCancelled { return }
                try JSONEncoder().encode(samples).write(to: url, options: .completeFileProtection)
            }
        } catch { log("inventory failed code=\((error as NSError).code)"); return }
        let priority = ["selected/", "/av1/", "/hevc/", "/-/"]
        func rank(_ key: String) -> Int { priority.firstIndex { key.contains($0) } ?? priority.count }
        let only = ProcessInfo.processInfo.environment["CINLUM_CHECK_FORMATS"]?.components(separatedBy: ",")
        let keys = samples.keys.filter { only?.contains($0) ?? true }.sorted { (rank($0), $0) < (rank($1), $1) }
        log("cases=\(keys.count)")
        var passed = 0
        for (index,key) in keys.enumerated() {
            if Task.isCancelled { return }
            status = "\(index+1) of \(keys.count) · \(key)"
            for sample in samples[key] ?? [] {
                if Task.isCancelled { return }
                if await check(sample, key) { passed += 1; break }
            }
        }
        status = "Passed \(passed) of \(keys.count) checks"
        log("complete \(passed)/\(keys.count)")
    }

    @MainActor private func check(_ sample: Sample, _ key: String) async -> Bool {
        defer { layer.player = nil; player.stop() }
        do {
            var session: PlaybackSessionInfo
            let version: MediaVersion?
            if CommandLine.arguments.contains("--local-audio") {
                session = PlaybackSessionInfo(streamUrl: sample.item, hlsStreamUrl: nil, container: key,
                    isDirectPlay: true, isOffline: true, headers: [], versionId: "local", audioStreams: [],
                    subtitleStreams: [], chapters: [], markers: [], resumePositionMs: 0, nextItem: nil, scrubBifUrl: nil, progressOwner: nil)
                version = nil
            } else {
                let prepared = try await state.engine.preparePlayback(serverId: sample.server, itemId: sample.item,
                    versionId: sample.version, quality: .original)
                session = prepared.session
                guard session.versionId == sample.version else { log("version mismatch \(key)"); return false }
                session.resumePositionMs = 0
                version = prepared.detail?.versions.first { $0.id == session.versionId }
            }
            player.isMuted = true
            player.load(session: session, settings: state.settings, version: version, audioOnly: sample.audioOnly,
                onProgress: { _,_,_ in }, onEnded: {})
            layer = AVPlayerLayer(player: player.avPlayer)
            let needsVideo = !sample.audioOnly && (version?.videoCodec != nil ||
                version?.streams.contains { $0.kind == .video } == true || !sample.hasAudio)
            var video = false, audio = false, advancing = false
            let needsAudio = sample.hasAudio || sample.audioOnly || !session.audioStreams.isEmpty
            for _ in 0..<96 {
                try await Task.sleep(for: .milliseconds(250))
                if player.playbackError != nil { break }
                if player.usesMpvBackend {
                    let mpv = player.mpvBackend
                    video = mpv.getFlag("vo-configured") == true && (mpv.getDouble("video-params/w") ?? 0) > 0
                    audio = (mpv.getDouble("audio-params/samplerate") ?? 0) > 0 && mpv.getString("current-ao") != nil
                    advancing = player.currentTimeMs > 1100 && player.isPlaying && !player.isBuffering
                } else if let current = player.avPlayer.currentItem {
                    video = layer.isReadyForDisplay
                    audio = current.tracks.contains { $0.isEnabled && $0.assetTrack?.mediaType == .audio }
                    advancing = current.currentTime().seconds > 1.1 && player.avPlayer.timeControlStatus == .playing
                }
                if advancing && (!needsVideo || video) && (!needsAudio || audio) { break }
            }
            let ok = advancing && (!needsVideo || video) && (!needsAudio || audio)
            if CommandLine.arguments.contains("--title-versions") && player.usesMpvBackend {
                let w = Int(player.mpvBackend.getDouble("video-params/w") ?? 0)
                let h = Int(player.mpvBackend.getDouble("video-params/h") ?? 0)
                log("decoded=\(w)x\(h)")
            }
            log("\(ok ? "PASS" : "FAIL") \(key) video=\(video) audio=\(audio) clock=\(advancing) native=\(player.usesMpvBackend) hls=\(player.usingHLS)")
            return ok
        } catch CinlumError.Network(let message) {
            let category = ["time", "connect", "decod", "404", "500", "502", "503", "status"].first { message.localizedCaseInsensitiveContains($0) }
            log("network \(key) reason=\(category ?? "other")")
        } catch { log("prepare failed \(key) code=\((error as NSError).code)") }
        return false
    }
}
#endif
