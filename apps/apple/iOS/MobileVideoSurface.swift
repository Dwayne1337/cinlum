import SwiftUI
import UIKit

struct MobileVideoSurface: UIViewRepresentable {
    let layer: CAMetalLayer

    func makeUIView(context: Context) -> Surface { Surface() }

    func updateUIView(_ view: Surface, context: Context) {
        view.attach(layer)
    }

    final class Surface: UIView {
        private var video: CAMetalLayer?

        func attach(_ video: CAMetalLayer) {
            if video.superlayer !== layer {
                if self.video?.superlayer === layer { self.video?.removeFromSuperlayer() }
                self.video = video
                layer.addSublayer(video)
            }
            resizeVideo()
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            resizeVideo()
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            resizeVideo()
        }

        private func resizeVideo() {
            guard bounds.width > 1, bounds.height > 1, let video, video.superlayer === layer else { return }
            let scale = traitCollection.displayScale
            guard scale > 0 else { return }
            // MoltenVK reads drawableSize in pixels and can leave it at the
            // previous orientation even when the layer's frame has changed.
            let pixels = CGSize(width: (bounds.width * scale).rounded(),
                                height: (bounds.height * scale).rounded())
            guard video.frame != bounds || video.contentsScale != scale || video.drawableSize != pixels else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            video.contentsScale = scale
            video.frame = bounds
            video.drawableSize = pixels
            CATransaction.commit()
        }
    }
}
