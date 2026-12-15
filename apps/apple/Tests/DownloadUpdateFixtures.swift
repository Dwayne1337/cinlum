import Foundation

@MainActor
enum DownloadUpdateFixtures {
    static func run() async throws {
        let engine = DownloadUpdateEngine(noHandle: .init())
        let state = AppState(engine: engine, settings: AppState.defaultSettings())
        state.activeProfile = UserProfile(id: "A", name: "Fixture", avatarUrl: nil, plexHomeUuid: nil,
                                          isPinProtected: false, isActive: true)
        var paused = engine.queued
        paused.status = .paused
        var other = paused
        other.id = "other"

        state.downloads = [paused, other]
        await state.retryDownload(paused, restart: false, revision: UUID())
        precondition(engine.retries.isEmpty && state.downloads == [paused, other])

        for restart in [false, true] {
            state.errorBanner = nil
            state.downloads = restart ? [other] : [paused, other]
            await state.retryDownload(paused, restart: restart, revision: state.profileRevision)
            precondition(state.downloads == (restart ? [other, engine.queued] : [engine.queued, other]))
            precondition(state.downloads.contains(where: \.canPause) && state.errorBanner == "Read failed")
        }
        precondition(engine.retries == [false, true])
        var completed = paused
        completed.status = .completed
        engine.downloadRows = [completed]
        state.downloads = [paused, other]
        state.errorBanner = nil
        await state.retryDownload(paused, restart: false, revision: state.profileRevision)
        precondition(state.downloads == [completed] && state.errorBanner == nil)

        let rule = SyncRule(id: "rule", serverId: "server", itemId: "show", title: "Show",
                            keepUnwatchedCount: 3, includeSpecials: false, profileId: "A", enabled: true)
        var existing = rule
        existing.id = "existing"
        state.syncRules = [existing]
        let warning = try state.createSyncRule(rule)
        precondition(warning?.contains("could not be refreshed") == true && state.syncRules == [existing, rule])
        try state.deleteSyncRule(rule)
        precondition(state.errorBanner == warning && state.syncRules == [existing])
        precondition(engine.writes == ["save rule", "remove rule"])

        state.errorBanner = nil
        engine.ruleRows = [rule]
        let refreshed = try state.createSyncRule(rule)
        precondition(refreshed == nil && state.syncRules == [rule])
        engine.ruleRows = [existing]
        try state.deleteSyncRule(rule)
        precondition(state.errorBanner == nil && state.syncRules == [existing])
        engine.rejectWrites = true
        do {
            _ = try state.createSyncRule(rule)
            preconditionFailure("Failed save treated as success")
        } catch { precondition(error.userFacingMessage == "Write failed") }
        do {
            try state.deleteSyncRule(existing)
            preconditionFailure("Failed removal treated as success")
        } catch { precondition(error.userFacingMessage == "Write failed") }
        precondition(state.syncRules == [existing] && engine.ruleReads == 4)
    }
}

private final class DownloadUpdateEngine: CinlumEngine, @unchecked Sendable {
    let queued = DownloadItem(id: "movie", serverId: "server", itemId: "movie", title: "Movie",
        subtitle: nil, mediaType: .movie, thumbUrl: nil, status: .queued, progress: 0, downloadedBytes: 0,
        totalBytes: 100, localPath: nil, errorMessage: nil, profileId: "A", versionId: "HD",
        durationMs: 120_000, progressOwner: nil)
    var retries = [Bool]()
    var downloadRows: [DownloadItem]?
    var ruleRows: [SyncRule]?
    var ruleReads = 0
    var writes = [String]()
    var rejectWrites = false

    override func resumeDownload(downloadId: String) async throws -> DownloadItem {
        precondition(downloadId == queued.id)
        retries.append(false)
        return queued
    }

    override func restartDownload(downloadId: String) async throws -> DownloadItem {
        precondition(downloadId == queued.id)
        retries.append(true)
        return queued
    }

    override func listDownloads() throws -> [DownloadItem] {
        guard let downloadRows else { throw CinlumError.Storage(message: "Read failed") }
        return downloadRows
    }

    override func upsertSyncRule(rule: SyncRule) throws {
        if rejectWrites { throw CinlumError.Storage(message: "Write failed") }
        writes.append("save " + rule.id)
    }

    override func removeSyncRule(ruleId: String) throws {
        if rejectWrites { throw CinlumError.Storage(message: "Write failed") }
        writes.append("remove " + ruleId)
    }

    override func listSyncRules() throws -> [SyncRule] {
        ruleReads += 1
        guard let ruleRows else { throw CinlumError.Storage(message: "Read failed") }
        return ruleRows
    }
}
