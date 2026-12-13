import SwiftUI

/// Own the hit area independently of the scaled video. Controls remain at 1×.
struct PlayerTouchSurface: View {
    @ObservedObject var player: VideoPlayerEngine
    let tap: () -> Void
    let seek: (Int64) -> Void
    let touching: (Bool) -> Void
    @GestureState private var pinching = false
    @State private var initialZoom: Double?

    var body: some View {
        GeometryReader { proxy in
            Color.clear.contentShape(Rectangle())
                .gesture(SpatialTapGesture(count: 2).onEnded { event in
                    let fraction = event.location.x / max(1, proxy.size.width)
                    if fraction < 0.4 { seek(-10_000) }
                    else if fraction > 0.6 { seek(10_000) }
                    else { tap() }
                }.exclusively(before: TapGesture().onEnded(tap)))
                .simultaneousGesture(MagnifyGesture()
                    .updating($pinching) { _, active, _ in active = true }
                    .onChanged { value in
                        if initialZoom == nil {
                            initialZoom = player.videoZoom
                            touching(true)
                        }
                        player.setZoom((initialZoom ?? 1) * value.magnification, notify: false)
                    })
                .onChange(of: pinching) { _, active in
                    guard !active else { return }
                    initialZoom = nil
                    touching(false)
                }
                .accessibilityHidden(true)
        }
    }
}
