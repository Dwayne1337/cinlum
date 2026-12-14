import SwiftUI
import CryptoKit

actor ProfileAvatarCache {
    private struct Key: Hashable {
        let identity: String
        let url: URL
    }

    private struct Request {
        let id: UUID
        let task: Task<Void, Never>
        var consumers: [UUID: CheckedContinuation<(Data, UUID)?, Never>]
    }

    static let shared = ProfileAvatarCache { url in
        let request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        guard let (data, response) = try? await URLSession.shared.data(for: request),
              let response = response as? HTTPURLResponse, (200..<300).contains(response.statusCode),
              !data.isEmpty else { return nil }
        return data
    }

    private let fetch: @Sendable (URL) async -> Data?
    private var memory: [String: Data] = [:]
    private var requests: [Key: Request] = [:]
    private var latest: [String: UUID] = [:]

    init(fetch: @escaping @Sendable (URL) async -> Data?) {
        self.fetch = fetch
    }

    private func path(_ identity: String) -> URL {
        let root = CinlumStorage.directory.appendingPathComponent("profile-avatars", isDirectory: true)
        try? FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let key = SHA256.hash(data: Data(identity.utf8)).map { String(format: "%02x", $0) }.joined()
        return root.appendingPathComponent(key)
    }

    func cached(_ identity: String) -> Data? {
        if let data = memory[identity] { return data }
        if let data = try? Data(contentsOf: path(identity)) {
            memory[identity] = data
            return data
        }
        return nil
    }

    func consumerCount(_ identity: String, url: URL) -> Int {
        requests[Key(identity: identity, url: url)]?.consumers.count ?? 0
    }

    func refreshed(_ identity: String, url: URL) async -> (Data, UUID)? {
        let key = Key(identity: identity, url: url)
        let consumer = UUID()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                guard !Task.isCancelled else { continuation.resume(returning: nil); return }
                if let id = requests[key]?.id {
                    latest[identity] = id
                    requests[key]?.consumers[consumer] = continuation
                    return
                }
                let id = UUID()
                latest[identity] = id
                let task = Task {
                    let data = await fetch(url)
                    // A cancelled request can finish after a replacement starts.
                    guard requests[key]?.id == id, let request = requests.removeValue(forKey: key) else { return }
                    let result = latest[identity] == id ? data.map { ($0, id) } : nil
                    for waiter in request.consumers.values { waiter.resume(returning: result) }
                }
                requests[key] = Request(id: id, task: task, consumers: [consumer: continuation])
            }
        } onCancel: {
            Task { await self.leave(key, consumer: consumer) }
        }
    }

    private func leave(_ key: Key, consumer: UUID) {
        guard let waiter = requests[key]?.consumers.removeValue(forKey: consumer) else { return }
        waiter.resume(returning: nil)
        if requests[key]?.consumers.isEmpty == true {
            requests.removeValue(forKey: key)?.task.cancel()
        }
    }

    // Call only after decoding succeeds, so a failed refresh cannot replace a valid avatar.
    func save(_ data: Data, identity: String, request: UUID) -> Bool {
        guard latest[identity] == request, !Task.isCancelled else { return false }
        memory[identity] = data
        try? data.write(to: path(identity), options: .atomic)
        return true
    }
}

struct ProfileAvatar: View {
    let identity: String
    let url: String?
    var size: CGFloat = 44
    @EnvironmentObject private var appState: AppState
    @State private var image: PlatformImage?

    var body: some View {
        Group {
            if let image { Image(platformImage: image).resizable().aspectRatio(contentMode: .fill) }
            else { Circle().fill(.white.opacity(0.08)).overlay(Image(systemName: "person.fill").foregroundStyle(.secondary)) }
        }
        .frame(width: size, height: size).clipShape(Circle())
        .task(id: "\(identity)|\(url ?? "")|\(appState.profileAvatarRevision)") {
            let cached = await ProfileAvatarCache.shared.cached(identity)
            guard !Task.isCancelled else { return }
            image = cached.flatMap { PlatformImage(data: $0) }
            guard let url, let url = URL(string: url),
                  let (data, request) = await ProfileAvatarCache.shared.refreshed(identity, url: url),
                  !Task.isCancelled,
                  let refreshed = PlatformImage(data: data) else { return }
            guard await ProfileAvatarCache.shared.save(data, identity: identity, request: request) else { return }
            if !Task.isCancelled { image = refreshed }
        }
    }
}
