import Foundation

extension AppState {
    func retryDownload(_ row: DownloadItem, restart: Bool, revision: UUID) async {
        guard revision == profileRevision else { return }
        do {
            let updated: DownloadItem
            if restart {
                updated = try await engine.restartDownload(downloadId: row.id)
            } else {
                updated = try await engine.resumeDownload(downloadId: row.id)
            }
            guard revision == profileRevision, updated.profileId == activeProfile?.id else { return }

            // Polling depends on a queued or active row, even if the first read fails.
            downloads.replaceOrAppend(updated)
            downloads = try engine.listDownloads()
        } catch {
            if revision == profileRevision { errorBanner = error.userFacingMessage }
        }
    }

    // Only the write throws. A later refresh failure must not invite another write.
    func createSyncRule(_ rule: SyncRule) throws -> String? {
        try engine.upsertSyncRule(rule: rule)
        syncRules.replaceOrAppend(rule)
        return reconcileSyncRules()
    }

    func deleteSyncRule(_ rule: SyncRule) throws {
        try engine.removeSyncRule(ruleId: rule.id)
        syncRules.removeAll { $0.id == rule.id && $0.profileId == rule.profileId }
        if let warning = reconcileSyncRules() { errorBanner = warning }
    }

    private func reconcileSyncRules() -> String? {
        do {
            syncRules = try engine.listSyncRules()
            return nil
        } catch {
            return "The change was saved, but the sync rule list could not be refreshed. \(error.userFacingMessage)"
        }
    }
}

private extension Array where Element: Identifiable {
    mutating func replaceOrAppend(_ row: Element) {
        if let index = firstIndex(where: { $0.id == row.id }) {
            self[index] = row
        } else {
            append(row)
        }
    }
}
