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
