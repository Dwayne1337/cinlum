import XCTest
import UIKit

final class VideoSurfaceTests: XCTestCase {
    @MainActor
    func testRotationAndLayerReplacement() {
        let surface = MobileVideoSurface.Surface()
        // A detached view can retain the simulator's native scale (2× on iPad).
        let scale = surface.traitCollection.displayScale
        XCTAssertGreaterThan(scale, 0)
        let portrait = CGSize(width: 402 * scale, height: 874 * scale)
        let landscape = CGSize(width: portrait.height, height: portrait.width)
        let video = CAMetalLayer()
        surface.attach(video)

        func resize(_ width: CGFloat, _ height: CGFloat) {
            surface.bounds = CGRect(x: 0, y: 0, width: width, height: height)
            surface.setNeedsLayout()
            surface.layoutIfNeeded()
            XCTAssertEqual(video.frame, surface.bounds)
            XCTAssertEqual(video.contentsScale, scale)
            XCTAssertEqual(video.drawableSize, CGSize(width: width * scale, height: height * scale))
        }

        resize(402, 874)
        resize(874, 402)
        // Simulate a renderer writing the old portrait size after rotation.
        video.drawableSize = portrait
        surface.attach(video)
        XCTAssertEqual(video.drawableSize, landscape)
        resize(402, 874)

        let replacement = CAMetalLayer()
        surface.attach(replacement)
        XCTAssertNil(video.superlayer)
        XCTAssertEqual(replacement.frame, surface.bounds)
        XCTAssertEqual(replacement.contentsScale, scale)
        XCTAssertEqual(replacement.drawableSize, portrait)
    }
}
