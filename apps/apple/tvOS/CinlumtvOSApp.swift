import SwiftUI

@main
struct CinlumtvOSApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var appState = AppState()

    var body: some Scene {
        WindowGroup {
            tvOSRootView()
                .environmentObject(appState)
                .environment(\.locale, Locale(identifier: appState.settings.languageCode))
                .onChange(of: scenePhase, initial: true) { _, phase in
                    appState.setRemoteForeground(phase == .active)
                }
                .onOpenURL { url in
                    appState.handleDeepLink(url)
                }
        }
    }
}
