import Foundation

extension MediaItem: Identifiable {}
struct CatalogCard: Identifiable {
    struct ID: Hashable {
        let source: CatalogSource
        let type: MediaType
        let providerID: String
    }

    let item: CatalogItem
    var id: ID { ID(source: item.source, type: item.mediaType, providerID: item.id) }
}
extension UserProfile: Identifiable {}
extension ServerConnection: Identifiable {}
extension LibrarySection: Identifiable {}
extension DownloadItem: Identifiable {}
extension SyncRule: Identifiable {}
extension LiveTvChannel: Identifiable {}
extension DvrRecording: Identifiable {}

// UniFFI's generated LocalizedError renders an enum debug description.
extension Error {
    var userFacingMessage: String {
        guard let error = self as? CinlumError else { return localizedDescription }
        switch error {
        case .ManagedUserCreated(let id, let message): return "Plex created profile \(id). \(message)"
        case .Network(let message), .Auth(let message), .NotFound(let message),
             .Storage(let message), .InvalidInput(let message), .Protocol(let message), .Internal(let message):
            return message
        }
    }
}

extension MediaItem {
    var scopedID: String { "\(serverId)::\(id)" }

    var episodeNumber: String? {
        guard mediaType == .episode else { return nil }
        let season = parentIndexNumber.map { String(format: "S%02d", $0) }
        let episode = indexNumber.map { String(format: "E%02d", $0) }
        let parts = [season, episode].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    var episodeContext: String? {
        guard mediaType == .episode else { return nil }
        let parts = [grandparentTitle, episodeNumber].compactMap { $0 }.filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}
extension LibrarySection {
    var scopedID: String { "\(serverId)::\(id)" }
}

extension ServerCopyRef {
    var scopedID: String { "\(serverId)::\(itemId)" }
}

extension Hub {
    var isHomeSection: Bool {
        let key = hubKey.lowercased()
        return key == "continue_watching" || key == "next_up" || key.hasPrefix("nextup:")
            || key.hasPrefix("recent_library:") || key.hasPrefix("recent_") || key.hasPrefix("recentlyadded")
    }
}

extension LiveTvChannel {
    var scopedID: [String] { [serverId, id] }
}

extension DvrRecording {
    var scopedID: [String] { [serverId, id] }
}
