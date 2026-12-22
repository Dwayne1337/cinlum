import XCTest

final class PhoneZoomTests: XCTestCase {
    private let zoom = PhoneZoom(viewport: CGSize(width: 840, height: 400), videoAspect: 1.5)

    func testTabletFillTracksViewportAcrossRotation() {
        for size in [CGSize(width: 1210, height: 834), CGSize(width: 834, height: 1210)] {
            let tablet = PhoneZoom(viewport: size, videoAspect: 16.0 / 9)
            XCTAssertEqual(tablet.fill, 16.0 * size.height / (9 * size.width), accuracy: 0.0001)
            XCTAssertEqual(tablet.target(tablet.fill * 0.96, current: 1, finishing: false), tablet.fill)
            XCTAssertEqual(tablet.target(tablet.fill * 0.90, current: 1, finishing: true), tablet.fill)
            XCTAssertEqual(tablet.target(1.02, current: tablet.fill, finishing: true), 1)
        }
    }

    func testPinchCatchesAndHoldsFillWithoutTrappingFreeZoom() {
        let fill = zoom.fill
        XCTAssertEqual(fill, 1.4, accuracy: 0.0001)
        XCTAssertEqual(zoom.target(1.34, current: 1.3, finishing: false), fill)
        XCTAssertEqual(zoom.target(1.5, current: fill, finishing: false), fill)
        XCTAssertEqual(zoom.target(1.54, current: fill, finishing: false), 1.54)
        XCTAssertEqual(zoom.target(1.5, current: 1.49, finishing: false), 1.5)
    }

    func testReleaseSnapsFromEitherSideAndShowsActualPercentage() {
        XCTAssertEqual(zoom.target(1.55, current: 1.55, finishing: true), zoom.fill)
        XCTAssertEqual(zoom.target(1.24, current: 1.24, finishing: true), zoom.fill)
        XCTAssertEqual(zoom.target(1.2, current: 1.2, finishing: true), 1.2)
        XCTAssertEqual(zoom.target(1.7, current: 1.7, finishing: true), 1.7)
        XCTAssertEqual(zoom.label(zoom.fill), "Fill · 140%")
        XCTAssertEqual(zoom.label(1.237), "124%")
        XCTAssertEqual(zoom.label(1), "100%")
    }

    func testFitRemainsReachableAndPortraitCanExceedTwoTimes() {
        let close = PhoneZoom(viewport: CGSize(width: 108, height: 100), videoAspect: 1)
        XCTAssertEqual(close.target(1.02, current: close.fill, finishing: true), 1)
        XCTAssertEqual(close.target(0.8, current: 1, finishing: false), 1)
        XCTAssertEqual(zoom.target(3, current: 2, finishing: false), 2)
        let portrait = PhoneZoom(viewport: CGSize(width: 400, height: 840), videoAspect: 1.5)
        XCTAssertEqual(portrait.fill, 3.15, accuracy: 0.0001)
        XCTAssertEqual(portrait.target(3.1, current: 3, finishing: false), portrait.fill)
        XCTAssertEqual(PhoneZoom(viewport: .zero, videoAspect: nil).fill, 1)
    }
}
