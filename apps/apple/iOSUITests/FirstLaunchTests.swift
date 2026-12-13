import XCTest
import UIKit

/// Runs on a newly created Simulator. No media account or network fixture is needed.
final class FirstLaunchTests: XCTestCase {
    @MainActor
    func testProviderFormsAndNavigationSurviveRelaunch() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments += ["-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()

        XCTAssertTrue(app.staticTexts["Connect Media Server"].waitForExistence(timeout: 20))
        XCTAssertTrue(app.buttons["Sign In with Plex"].exists)

        app.segmentedControls.buttons["Jellyfin"].tap()
        XCTAssertTrue(app.textFields["Server URL"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.textFields["Username"].exists)
        XCTAssertTrue(app.secureTextFields["Password"].exists)
        XCTAssertTrue(app.buttons["Quick Connect"].exists)
        XCTAssertFalse(app.buttons["Quick Connect"].isEnabled)

        app.segmentedControls.buttons["Emby"].tap()
        XCTAssertTrue(app.textFields["Server URL"].exists)
        XCTAssertFalse(app.buttons["Quick Connect"].exists)
        app.buttons["Close"].tap()
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].waitForExistence(timeout: 5))

        // The same suite exercises both the phone's tab bar and the tablet layout.
        let tablet = UIDevice.current.userInterfaceIdiom == .pad
        let settings = tablet ? app.descendants(matching: .any)["Settings"].firstMatch : app.tabBars.buttons["Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        settings.tap()
        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
        let home = tablet ? app.descendants(matching: .any)["Home"].firstMatch : app.tabBars.buttons["Home"]
        XCTAssertTrue(home.waitForExistence(timeout: 5))
        home.tap()
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].waitForExistence(timeout: 5))
        app.terminate()
        app.launch()
        XCTAssertTrue(app.staticTexts["Connect Media Server"].waitForExistence(timeout: 20))
        app.buttons["Close"].tap()
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.state, .runningForeground)
    }
}
