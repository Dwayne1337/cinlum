import SwiftUI

struct HomeCustomizationView: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    private var accent: Color { CinlumTheme.accent(from: appState.settings.accentHex) }
    private var surface: Color { CinlumTheme.surface(for: appState.settings.themeMode) }

    #if os(tvOS)
    @Namespace private var editorFocus
    #endif

    var body: some View {
        let hubs = appState.orderedHomeHubs
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 5) {
                    Text("Customize Home Screen").font(.title2.bold())
                    Text("Choose your sections and put them in your preferred order.")
                        .font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Done") { dismiss() }
                    #if os(tvOS)
                    .prefersDefaultFocus(true, in: editorFocus)
                    #endif
            }
            .padding(24)
            Divider().opacity(0.3)
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    #if !os(iOS)
                    VStack(alignment: .leading, spacing: 14) {
                        Text("FEATURED").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        HStack(spacing: 16) {
                            VStack(alignment: .leading, spacing: 4) {
                                Label("Featured Banner", systemImage: "rectangle.topthird.inset.filled").fontWeight(.medium)
                                Text("Show the large artwork and play button at the top.")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Toggle("Featured Banner", isOn: visibility("featured"))
                                .labelsHidden().homeToggleStyle()
                        }
                    }
                    .padding(18).frame(maxWidth: .infinity, alignment: .leading)
                    .background(surface, in: RoundedRectangle(cornerRadius: 14))
                    #endif

                    VStack(alignment: .leading, spacing: 14) {
                        Text("SECTIONS").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        Text("Hidden sections stay available in your libraries and search. New sections appear automatically.")
                            .font(.caption).foregroundStyle(.secondary)
                        ForEach(hubs, id: \.id) { hub in
                            HStack(spacing: 10) {
                                #if os(iOS)
                                if let library = appState.recentLibrary(hub) {
                                    LibraryLabel(library: library, recent: true, customization: true)
                                } else {
                                    Text(hub.title).fontWeight(.medium)
                                }
                                #else
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(appState.homeTitle(hub)).fontWeight(.medium).fixedSize(horizontal: false, vertical: true)
                                    Text(sectionSubtitle(hub)).font(.caption).foregroundStyle(.secondary)
                                }
                                #endif
                                Spacer()
                                Toggle(appState.homeTitle(hub), isOn: visibility(hub.id))
                                    .labelsHidden().homeToggleStyle()
                                Button { appState.moveHomeSection(hub.id, by: -1) } label: { Image(systemName: "chevron.up") }
                                    .disabled(hubs.first?.id == hub.id)
                                    .help("Move Up").accessibilityLabel("Move \(appState.homeTitle(hub)) Up")
                                Button { appState.moveHomeSection(hub.id, by: 1) } label: { Image(systemName: "chevron.down") }
                                    .disabled(hubs.last?.id == hub.id)
                                    .help("Move Down").accessibilityLabel("Move \(appState.homeTitle(hub)) Down")
                            }
                            if hub.id != hubs.last?.id { Divider().opacity(0.2) }
                        }
                        if hubs.isEmpty {
                            Text("Sections will appear here when your server's home content is available.")
                                .font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                    .padding(18).frame(maxWidth: .infinity, alignment: .leading)
                    .background(surface, in: RoundedRectangle(cornerRadius: 14))
                    Button("Restore Default Home Screen") { appState.resetHomeLayout() }
                        .buttonStyle(.bordered)
                        #if os(tvOS)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                        #endif
                }.padding(24).blendedScrollbars()
            }
        }
        #if os(tvOS)
        .focusScope(editorFocus)
        .frame(maxWidth: 1400, maxHeight: .infinity)
        #elseif os(macOS)
        .frame(minWidth: 480, idealWidth: 560, maxWidth: 640, minHeight: 420, idealHeight: 640)
        #endif
        .background(CinlumTheme.background(for: appState.settings.themeMode))
        .cinlumControlTint(accent)
    }

    private func sectionSubtitle(_ hub: Hub) -> String {
        let count = "\(hub.items.count) \(hub.items.count == 1 ? "title" : "titles")"
        if let server = appState.servers.first(where: { $0.id == hub.serverId }) {
            return "\(String(describing: server.serverType).capitalized) · \(count)"
        }
        return "All servers · \(count)"
    }

    private func visibility(_ id: String) -> Binding<Bool> {
        Binding(get: { appState.homeSectionVisible(id) }, set: { appState.setHomeSectionVisible(id, visible: $0) })
    }
}

private extension View {
    @ViewBuilder func homeToggleStyle() -> some View {
        #if os(tvOS)
        self
        #else
        self.toggleStyle(.switch).controlSize(.small)
        #endif
    }
}
