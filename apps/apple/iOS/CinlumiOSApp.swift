import SwiftUI

@main
struct CinlumiOSApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var appState = AppState()

    #if CINLUM_PLAYBACK_CHECK
    @State private var check = CommandLine.arguments.contains("--cinlum-format-check")
    #endif

    var body: some Scene {
        WindowGroup {
            iOSRootView()
                #if CINLUM_PLAYBACK_CHECK
                .fullScreenCover(isPresented: $check) { PlaybackCheck() }
                #endif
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
