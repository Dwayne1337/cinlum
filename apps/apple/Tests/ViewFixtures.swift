import SwiftUI

@MainActor
enum ViewFixtures {
    static func checkAdministration() {
        var dashboard = AdminDashboardSnapshot(serverId: "A", serverName: "A", activeSessions: [],
            activities: [], activitiesLoaded: false, recentHistory: [], libraries: [], shareableSections: [],
            shareableSectionsLoaded: true, sharedServersLoaded: true, users: [], totalHistoryCount: 0, historyLoaded: true)
        let now = Date()
        let sent = now.addingTimeInterval(-15)
        let requests = ["optimize": sent, "clean_bundles": sent]
        precondition(dashboard.pendingMaintenance(requests, now: now) == requests)
        dashboard.activitiesLoaded = true
        precondition(dashboard.pendingMaintenance(requests, now: sent) == requests)
        precondition(dashboard.pendingMaintenance(requests, now: now).isEmpty)
        for (title, action) in [("Optimizing database", "optimize"), ("Clean Bundles", "clean_bundles")] {
            dashboard.activities = [AdminActivity(uuid: "1", title: title, subtitle: "", progress: 5)]
            precondition(dashboard.pendingMaintenance(requests, now: now) == [action: sent])
        }

        let partial = CinlumError.ManagedUserCreated(userId: "7", recovery: "Set a PIN.")
        let uncertain = CinlumError.ManagedUserCreationUncertain(message: "Check for the profile before retrying.")
        precondition(AdminNotice(creationError: partial) == .warning("Plex created profile 7. Set a PIN."))
        precondition(AdminNotice(creationError: uncertain) == .warning("Check for the profile before retrying."))
        precondition(AdminNotice(creationError: CinlumError.Auth(message: "Rejected")) == nil)
        precondition(!AdminNotice.success("Created").isWarning && AdminNotice.warning("Incomplete").isWarning)
    }

    static func checkDiscovery() {
        let jellyfin = DiscoveredServer(id: "j", name: "Jellyfin", address: "jellyfin", serverType: .jellyfin)
        let emby = DiscoveredServer(id: "e", name: "Emby", address: "emby", serverType: .emby)
        precondition(AddServerSheet.matchingServers([jellyfin, emby], isEmby: false) == [jellyfin])
        precondition(AddServerSheet.matchingServers([jellyfin, emby], isEmby: true) == [emby])
        precondition(AddServerSheet.matchingServers([emby], isEmby: false).isEmpty)
    }

    static func checkTheme() {
        precondition(Color(hex: "E5A00D") == Color(red: 229 / 255, green: 160 / 255, blue: 13 / 255))
        precondition(Color(hex: " #e5a00d ") == Color(hex: "E5A00D"))
        for invalid in ["12zz34", "0x1234", "abcd", "abcdef0"] {
            precondition(Color(hex: invalid) == nil)
            precondition(CinlumTheme.accent(from: invalid) == CinlumTheme.accent(from: ""))
        }

        for (start, delta, expected) in [(19, -2, 18), (83, 2, 84), (18, -2, 18), (84, 2, 84),
                                         (21, -2, 19), (81, 2, 83)] {
            precondition(CinlumStepper<Int32>.adjusted(Int32(start), by: delta, in: 18...84) == Int32(expected))
        }
    }
}
