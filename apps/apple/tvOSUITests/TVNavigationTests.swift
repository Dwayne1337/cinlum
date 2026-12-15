import XCTest

/// Run on a clean tvOS simulator. Do not sign in or modify a viewer's library.
final class TVNavigationTests: XCTestCase {
    @MainActor
    func testFirstLaunchAndProviderNavigation() throws {
        let app = XCUIApplication()
        let remote = XCUIRemote.shared
        app.launch()
        let title = app.staticTexts["Connect a server"]
        XCTAssertTrue(title.waitForExistence(timeout: 12))
        XCTAssertTrue(app.buttons["Sign in with Plex"].exists)
        remote.press(.down)
        remote.press(.select)
        let quick = app.buttons["Quick Connect"]
        XCTAssertTrue(quick.waitForExistence(timeout: 4))
        XCTAssertTrue(app.textFields["Server URL"].exists)
        XCTAssertTrue(app.textFields["Username"].exists)
        XCTAssertFalse(quick.isEnabled)
        XCTAssertGreaterThan(app.textFields["Username"].frame.width, app.frame.width / 3)
        remote.press(.down)
        remote.press(.select)
        XCTAssertTrue(quick.waitForNonExistence(timeout: 4))
        XCTAssertTrue(app.buttons["Connect"].exists)
        remote.press(.menu)
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.state, .runningForeground)
    }
}
