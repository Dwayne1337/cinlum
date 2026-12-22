import SwiftUI

struct MobileSpotlight: View {
    let items: [MediaItem]
    let details: (MediaItem) -> Void
    @State private var selection: String?
    @State private var wide = false
    @State private var heights: [String: CGFloat] = [:]
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        if let first = items.first {
            let current = items.first { $0.scopedID == selection } ?? first
            VStack(spacing: 0) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(alignment: .top, spacing: 0) {
                        ForEach(items, id: \.scopedID) { item in
                            SpotlightPage(item: item, wide: wide) { details(item) }
                                .containerRelativeFrame(.horizontal)
                                // Measure independently of the visible page. A wide image
                                // should not inherit the height of a square neighbor.
                                .fixedSize(horizontal: false, vertical: true)
                                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: {
                                    heights[item.scopedID] = $0
                                }
                                .id(item.scopedID)
                        }
                    }
                    .scrollTargetLayout()
                }
                .frame(height: heights[current.scopedID], alignment: .top)
                .animation(reduceMotion ? nil : .easeInOut(duration: 0.22), value: current.scopedID)
                .onChange(of: items.map(\.scopedID)) { _, keys in
                    heights = heights.filter { keys.contains($0.key) }
                    if let selection, !keys.contains(selection) { self.selection = keys.first }
                }
                .scrollTargetBehavior(.paging)
                .scrollPosition(id: $selection)
                .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                .accessibilityIdentifier("discover.featured")
                if items.count > 1 {
                    HStack(spacing: 6) {
                        ForEach(items, id: \.scopedID) { item in
                            let active = current.scopedID == item.scopedID
                            Capsule()
                                .fill(active ? Color.accentColor : .white.opacity(0.35))
                                .frame(width: active ? 18 : 6, height: 6)
                        }
                    }
                    .padding(.vertical, 10)
                    .accessibilityHidden(true)
                }
            }
            .onGeometryChange(for: Bool.self) { $0.size.width >= 590 } action: { wide = $0 }
            .foregroundStyle(.white)
            .background(.black)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            .environment(\.colorScheme, .dark)
        }
    }
}

private struct SpotlightPage: View {
    let item: MediaItem
    let wide: Bool
    let details: () -> Void
    @EnvironmentObject private var appState: AppState
    @Environment(\.playbackScene) private var scene
    @State private var failed = Set<URL>()

    private var artwork: URL? {
        let options = [wide ? nil : item.squareArtUrl, item.artUrl, item.thumbUrl, item.squareArtUrl]
        return options.compactMap { $0 }.compactMap(URL.init(string:)).first { !failed.contains($0) }
    }

    private var facts: String {
        let kind = item.mediaType == .episode ? (item.episodeContext ?? "Episode")
            : (item.mediaType == .show ? "TV Show" : "Movie")
        return [kind, item.contentRating, item.year.map(String.init)].compactMap { $0 }
            .filter { !$0.isEmpty }.joined(separator: "  ·  ")
    }

    private var playLabel: String {
        guard item.viewOffsetMs > 0 else { return "Play" }
        let remaining = item.durationMs - item.viewOffsetMs
        return remaining > 0 ? "\((remaining + 59_999) / 60_000) min left" : "Resume"
    }

    var body: some View {
        let layout = wide ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
        layout {
            if let url = artwork {
                DetailArtwork(url: url, square: url.absoluteString == item.squareArtUrl) {
                    failed.insert(url)
                }
                .id(url)
                .frame(maxHeight: wide ? 360 : 400)
                .contentShape(Rectangle())
                .onTapGesture(perform: details)
            }
            VStack(spacing: 8) {
                MobileMediaTitle(item: item, centered: true)
                Text(facts).font(.subheadline.weight(.medium)).foregroundStyle(.white.opacity(0.8))
                    .lineLimit(2)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 10) { actions }.fixedSize()
                    VStack(spacing: 8) { actions }
                }
                .buttonStyle(.plain)
                if let summary = item.summary, !summary.isEmpty {
                    Text(summary)
                        .font(.subheadline).foregroundStyle(.white.opacity(0.72))
                        .lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
            }
            .multilineTextAlignment(.center)
            .padding(.horizontal, 12).padding(.vertical, 8)
            .frame(maxWidth: .infinity)
        }
    }

    @ViewBuilder private var actions: some View {
        Button {
            Task { await appState.playMedia(item, scene: scene) }
        } label: {
            Label(playLabel, systemImage: "play.fill")
                .font(.subheadline.bold()).foregroundStyle(.black)
                .padding(.horizontal, 20).frame(minHeight: 44)
                .background(CinlumTheme.accent(from: appState.settings.accentHex), in: Capsule())
        }
        Button(action: details) {
            Label("Details", systemImage: "info.circle")
                .font(.subheadline.weight(.semibold))
                .padding(.horizontal, 16).frame(minHeight: 44)
                .background(.white.opacity(0.13), in: Capsule())
        }
        .accessibilityIdentifier("discover.details." + item.id)
    }
}
