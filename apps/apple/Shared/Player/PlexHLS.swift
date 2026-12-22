import Foundation

/// Plex must make its conversion decision for the same session and media
/// index that AVPlayer will request. Keep the original escaped query intact.
struct PlexHLS {
    let playlist: URL
    let decision: URL

    init?(_ url: URL, restarting: Bool = false) {
        guard var parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.path.hasSuffix("/video/:/transcode/universal/start.m3u8"),
              let fields = parts.percentEncodedQueryItems,
              fields.contains(where: { $0.name == "session" }) else { return nil }
        if restarting {
            let id = UUID().uuidString.lowercased()
            parts.percentEncodedQueryItems = fields.map { field in
                switch field.name {
                case "session", "X-Plex-Session-Identifier": return URLQueryItem(name: field.name, value: id)
                case "directStream", "directStreamAudio": return URLQueryItem(name: field.name, value: "0")
                default: return field
                }
            }
        }
        guard let playlist = parts.url else { return nil }
        parts.percentEncodedPath = String(parts.percentEncodedPath.dropLast("start.m3u8".count)) + "decision"
        guard let decision = parts.url else { return nil }
        self.playlist = playlist
        self.decision = decision
    }

    // A Plex conversion may omit embedded tracks as well as sidecars.
    func burningSubtitle(_ streamID: String) -> URL? {
        guard !streamID.isEmpty, var parts = URLComponents(url: playlist, resolvingAgainstBaseURL: false),
              var fields = parts.percentEncodedQueryItems else { return nil }
        fields.removeAll { ["subtitleStreamID", "subtitles"].contains($0.name) }
        guard let id = UInt64(streamID) else { return nil }
        fields.append(URLQueryItem(name: "subtitleStreamID", value: String(id)))
        fields.append(URLQueryItem(name: "subtitles", value: "burn"))
        parts.percentEncodedQueryItems = fields
        return parts.url
    }

    func pictureInPictureURL(audioID: String?, subtitleID: String?) -> URL? {
        guard var parts = URLComponents(url: playlist, resolvingAgainstBaseURL: false),
              var fields = parts.percentEncodedQueryItems else { return nil }
        fields.removeAll { ["audioStreamID", "subtitleStreamID", "subtitles"].contains($0.name) }
        if let audioID, let audio = UInt64(audioID) {
            fields.append(URLQueryItem(name: "audioStreamID", value: String(audio)))
        }
        if let subtitleID {
            guard let subtitle = UInt64(subtitleID) else { return nil }
            fields.append(URLQueryItem(name: "subtitleStreamID", value: String(subtitle)))
            fields.append(URLQueryItem(name: "subtitles", value: "burn"))
        } else {
            fields.append(URLQueryItem(name: "subtitleStreamID", value: "0"))
        }
        parts.percentEncodedQueryItems = fields
        return parts.url
    }

    func prepare() async {
        // Some older servers do not implement decision. In that case still
        // allow a normal start rather than treating the preflight as fatal.
        let request = URLRequest(url: decision, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 8)
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForResource = 8
        let session = URLSession(configuration: configuration)
        defer { session.invalidateAndCancel() }
        _ = try? await session.data(for: request)
    }
}

/// A temporary subtitle transcode must not replace the ordinary playback
/// route. Once direct playback fails, HLS becomes that route for this load.
struct AVPlaybackRoute {
    private(set) var preferred: URL?
    let hls: URL?

    init(preferred: URL? = nil, hls: URL? = nil) {
        self.preferred = preferred
        self.hls = hls
    }

    func prefersPictureInPicture(enabled: Bool, audioOnly: Bool, shader: String,
                                 needsConversion: Bool, session: PlaybackSessionInfo) -> Bool {
        guard enabled, !audioOnly, shader == "none" else { return false }
        guard needsConversion else { return true }
        guard let hls else { return false }
        // Plex conversion can collapse multiple audio tracks and omit embedded
        // subtitles. Preserve the original file's choices ahead of automatic PiP.
        if PlexHLS(hls) != nil {
            if session.subtitleStreams.contains(where: { !$0.isExternal }) { return false }
            if session.audioStreams.filter({ !$0.isExternal }).count > 1 { return false }
        }
        return true
    }

    var hasFallback: Bool { hls != nil && preferred != hls }

    mutating func takeFallback() -> URL? {
        guard hasFallback else { return nil }
        preferred = hls
        return preferred
    }

    func reloadURL(burning subtitleID: String?) -> URL? {
        guard let subtitleID else { return preferred }
        guard let hls else { return nil }
        return PlexHLS(hls, restarting: true)?.burningSubtitle(subtitleID)
    }
}

extension ScopedTrackPref {
    fileprivate static let plexSubtitlePrefix = "plex-burn:"

    // A replacement HLS item can expose only a fallback audio track, or
    // none at all. Only an explicit audio selection should replace the ID.
    func preservingAudio(from previous: ScopedTrackPref?) -> Self {
        var result = self
        result.audioStreamId = previous?.itemKey == itemKey ? previous?.audioStreamId : nil
        return result
    }

    var plexSubtitleID: String? {
        guard let subtitleStreamId, subtitleStreamId.hasPrefix(Self.plexSubtitlePrefix) else { return nil }
        return String(subtitleStreamId.dropFirst(Self.plexSubtitlePrefix.count))
    }
}

/// A burned sidecar has no native AV selection. Keep the route choice through
/// item replacement, including the interval before AV reports its track groups.
enum AVSubtitleChoice: Equatable {
    case automatic
    case off
    case native(String)
    case pendingPlex(String)
    case plex(String)

    static func restore(_ pref: ScopedTrackPref?, session: PlaybackSessionInfo, route: AVPlaybackRoute) -> Self {
        guard let pref, pref.itemKey.hasSuffix("::" + session.versionId) else { return .automatic }
        guard let saved = pref.subtitleStreamId else { return .off }
        guard let id = pref.plexSubtitleID else { return .native(saved) }
        guard !session.isOffline,
              session.subtitleStreams.contains(where: { $0.kind == .subtitle && $0.id == id }),
              route.reloadURL(burning: id) != nil else { return .automatic }
        return .plex(id)
    }

    var plexID: String? {
        switch self {
        case .plex(let id), .pendingPlex(let id): return id
        default: return nil
        }
    }

    mutating func confirmReload() -> Bool {
        guard case .pendingPlex(let id) = self else { return false }
        self = .plex(id)
        return true
    }

    // Retry skips the failing transcode. Clear a previously saved route
    // only if it was the one that failed, keeping other track choices.
    mutating func retryWithoutPlex(saved: ScopedTrackPref?) -> Bool {
        guard let id = plexID else { return false }
        self = .off
        return saved?.plexSubtitleID == id
    }

    var nativeID: String? {
        if case .native(let id) = self { return id }
        return nil
    }

    func persistedID(selected: String?, previous: String? = nil) -> String? {
        switch self {
        case .pendingPlex: return previous
        case .plex(let id): return ScopedTrackPref.plexSubtitlePrefix + id
        case .off: return nil
        case .native(let id): return id
        case .automatic: return selected
        }
    }
}
