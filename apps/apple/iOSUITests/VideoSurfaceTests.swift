import XCTest
import UIKit

final class VideoSurfaceTests: XCTestCase {
    @MainActor
    func testRotationAndLayerReplacement() {
        let surface = MobileVideoSurface.Surface()
        surface.traitOverrides.displayScale = 3
        let video = CAMetalLayer()
        surface.attach(video)

        func resize(_ width: CGFloat, _ height: CGFloat) {
            surface.bounds = CGRect(x: 0, y: 0, width: width, height: height)
            surface.setNeedsLayout()
            surface.layoutIfNeeded()
            XCTAssertEqual(video.frame, surface.bounds)
            XCTAssertEqual(video.drawableSize, CGSize(width: width * 3, height: height * 3))
        }

        resize(402, 874)
        resize(874, 402)
        // Simulate a renderer writing the old portrait size after rotation.
        video.drawableSize = CGSize(width: 1206, height: 2622)
        surface.attach(video)
        XCTAssertEqual(video.drawableSize, CGSize(width: 2622, height: 1206))
        resize(402, 874)

        let replacement = CAMetalLayer()
        surface.attach(replacement)
        XCTAssertNil(video.superlayer)
        XCTAssertEqual(replacement.frame, surface.bounds)
        XCTAssertEqual(replacement.drawableSize, CGSize(width: 1206, height: 2622))
    }
}
