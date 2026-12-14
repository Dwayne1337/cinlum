import SwiftUI

@MainActor
enum ViewFixtures {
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
