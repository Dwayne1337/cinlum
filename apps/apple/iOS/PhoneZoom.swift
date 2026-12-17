import Foundation

/// Pinch scales are relative to aspect fit, even when playback starts in Fill.
struct PhoneZoom {
    let fill: Double

    init(viewport: CGSize, videoAspect: Double?) {
        guard let videoAspect, videoAspect.isFinite, videoAspect > 0,
              viewport.width > 0, viewport.height > 0 else {
            fill = 1
            return
        }
        let ratio = (viewport.width / viewport.height) / videoAspect
        let scale = max(ratio, 1 / ratio)
        fill = scale.isFinite ? scale : 1
    }

    func target(_ proposed: Double, current: Double, finishing: Bool) -> Double {
        let scale = min(max(proposed, 1), max(2, fill))
        guard scale > 1.01 else { return 1 }
        let holdingFill = abs(current - fill) < 0.001
        let tolerance = finishing ? 0.12 : (holdingFill ? 0.09 : 0.05)
        // Leave room to reach Fit when the two aspect ratios nearly match.
        let radius = min(tolerance * fill, 0.6 * (fill - 1))
        if fill > 1.01, abs(scale - fill) <= radius { return fill }
        return finishing && scale < 1.05 ? 1 : scale
    }

    func label(_ scale: Double) -> String {
        let percent = "\(Int((scale * 100).rounded()))%"
        return fill > 1.01 && abs(scale - fill) < 0.001 ? "Fill · \(percent)" : percent
    }
}
