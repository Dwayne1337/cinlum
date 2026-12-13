import SwiftUI

@main
struct CinlumtvOSApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var appState = AppState()

    var body: some Scene {
        WindowGroup {
            tvOSRootView()
                .environmentObject(appState)
                .onChange(of: scenePhase, initial: true) { _, phase in
                    appState.setRemoteForeground(phase == .active)
                }
                .onOpenURL { url in
                    appState.handleDeepLink(url)
                }
        }
    }
}
