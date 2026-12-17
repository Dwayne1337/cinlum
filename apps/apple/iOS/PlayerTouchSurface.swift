import AVFoundation
import SwiftUI

/// Own the hit area independently of the scaled video. Controls remain at 1×.
struct PlayerTouchSurface: View {
    @ObservedObject var player: VideoPlayerEngine
    let tap: () -> Void
    let seek: (Int64) -> Void
    let touching: (Bool) -> Void
    @GestureState private var pinching = false
    @State private var initialZoom: Double?
    @Binding var zoomLabel: String?

    private var videoAspect: Double? {
        if player.usesMpvBackend {
            let mpv = player.mpvBackend
            guard let aspect = mpv.getDouble("video-params/aspect"), aspect > 0 else { return nil }
            let rotation = mpv.getDouble("video-params/rotate") ?? 0
            return rotation.truncatingRemainder(dividingBy: 180) == 0 ? aspect : 1 / aspect
        }
        guard let size = player.avPlayer.currentItem?.presentationSize, size.height > 0 else { return nil }
        return size.width / size.height
    }

    private func pinch(_ magnification: Double, in size: CGSize, finishing: Bool) {
        guard !player.audioOnly, magnification.isFinite else { return }
        let phone = UIDevice.current.userInterfaceIdiom == .phone
        let aspect = phone && player.videoFit != .stretch ? videoAspect : nil
        let zoom = PhoneZoom(viewport: size, videoAspect: aspect)
        let current = player.videoZoom * (player.videoFit == .fill ? zoom.fill : 1)
        if initialZoom == nil {
            initialZoom = current
            touching(true)
        }
        let proposed = (initialZoom ?? current) * magnification
        guard phone, player.videoFit != .stretch, player.videoFit != .fill || aspect != nil else {
            player.setZoom(proposed, notify: false)
            if phone { zoomLabel = zoom.label(player.videoZoom) }
            return
        }
        let target = zoom.target(proposed, current: current, finishing: finishing)
        // Store a snapped Fill as the player's native mode so it survives rotation.
        // Very tall viewports can also need more than the zoom slider's 3× limit.
        let useFill = (target == zoom.fill && zoom.fill > 1.01) || target > 3
        let mode: VideoFit = useFill ? .fill : .fit
        // A mode change also changes the base scale. Animating the old multiplier
        // over the new base would briefly magnify the video twice.
        let animate = finishing && player.videoFit == mode
        withAnimation(animate ? .easeInOut(duration: 0.35) : nil) {
            if player.videoFit != mode { player.videoFit = mode }
            let scale = useFill ? target / zoom.fill : target
            if player.videoZoom != scale { player.setZoom(scale, notify: false) }
        }
        zoomLabel = zoom.label(player.videoZoom * (useFill ? zoom.fill : 1))
    }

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
                        pinch(value.magnification, in: proxy.size, finishing: false)
                    }
                    .onEnded { value in
                        pinch(value.magnification, in: proxy.size, finishing: true)
                    })
                .onChange(of: pinching) { _, active in
                    guard !active else { return }
                    initialZoom = nil
                    touching(false)
                }
                .task(id: pinching) {
                    guard !pinching, zoomLabel != nil else { return }
                    do { try await Task.sleep(for: .milliseconds(800)) } catch { return }
                    withAnimation(.easeOut(duration: 0.15)) { zoomLabel = nil }
                }
                .accessibilityHidden(true)
        }
    }
}
