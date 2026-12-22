import XCTest

final class MiniPlayerLayoutTests: XCTestCase {
    func testPlayerFollowsBarWithoutMovingLastRow() {
        let safe = CGRect(x: 0, y: 0, width: 402, height: 49)
        let full = CGRect(x: 21, y: 0, width: 360, height: 62)
        let collapsed = CGRect(x: 28, y: 7, width: 48, height: 48)
        func layout(_ controls: CGRect) -> MiniPlayerLayout {
            let room = MiniPlayerLayout.trailingSpace(beside: controls, in: safe, rightToLeft: false)
            return MiniPlayerLayout(compactHeight: false, barHeight: safe.height, spaceBesideTab: room)
        }

        XCTAssertEqual(layout(full).bottomInset, 59)
        XCTAssertEqual(layout(collapsed).bottomInset, 0)
        XCTAssertEqual(layout(collapsed).scrollMargin, layout(full).scrollMargin)
        XCTAssertEqual(layout(full).scrollMargin - layout(full).size.height, 20)
        XCTAssertFalse(layout(full.union(collapsed)).besideTab)
        XCTAssertFalse(layout(.null).besideTab)
    }

    func testLandscapeRespectsSafeAreaAndMirroredControls() {
        let safe = CGRect(x: 62, y: 0, width: 750, height: 44)
        let left = CGRect(x: 38, y: 0, width: 44, height: 44)
        let right = CGRect(x: 792, y: 0, width: 44, height: 44)
        let room = MiniPlayerLayout.trailingSpace(beside: left, in: safe, rightToLeft: false)
        XCTAssertEqual(room, 730)
        XCTAssertEqual(MiniPlayerLayout.trailingSpace(beside: right, in: safe, rightToLeft: true), room)
        XCTAssertEqual(MiniPlayerLayout.trailingSpace(beside: right, in: safe, rightToLeft: false), 0)
        XCTAssertEqual(MiniPlayerLayout(compactHeight: true, barHeight: 44, spaceBesideTab: room).bottomInset, 0)
        XCTAssertEqual(MiniPlayerLayout(compactHeight: true, barHeight: 44).bottomInset, 54)
    }

    func testNarrowWindowKeepsPlayerAboveButton() {
        let layout = MiniPlayerLayout(compactHeight: false, barHeight: 49, spaceBesideTab: 240)
        XCTAssertFalse(layout.besideTab)
        XCTAssertEqual(layout.bottomInset, 59)
        XCTAssertEqual(MiniPlayerLayout(compactHeight: false, barHeight: 0).bottomInset, 10)
    }
}
