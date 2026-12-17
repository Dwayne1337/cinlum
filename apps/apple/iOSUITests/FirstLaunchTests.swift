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
        XCTAssertGreaterThanOrEqual(app.buttons["Quick Connect"].frame.minY - app.buttons["Connect"].frame.maxY, 10)

        app.segmentedControls.buttons["Emby"].tap()
        XCTAssertTrue(app.textFields["Server URL"].exists)
        XCTAssertFalse(app.buttons["Quick Connect"].exists)
        app.buttons["Close"].tap()
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].waitForExistence(timeout: 5))

        // The iPad sidebar exposes both the row text and its decorative icon as "Home".
        let destinations = UIDevice.current.userInterfaceIdiom == .pad ? app.staticTexts : app.tabBars.buttons
        func selectDestination(_ title: String) {
            let destination = destinations[title]
            XCTAssertTrue(destination.waitForExistence(timeout: 5))
            XCTAssertTrue(destination.wait(for: \.isHittable, toEqual: true, timeout: 5))
            destination.tap()
        }
        if UIDevice.current.userInterfaceIdiom == .pad {
            selectDestination("Playlists")
            XCTAssertTrue(app.staticTexts["No Playlists"].waitForExistence(timeout: 5))
        }
        selectDestination("Settings")
        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
        app.buttons["Home Screen"].tap()
        XCTAssertTrue(app.navigationBars["Home Screen"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.switches["Featured Banner"].exists)
        app.navigationBars["Home Screen"].buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["Sidebar"].waitForExistence(timeout: 5))
        app.buttons["Sidebar"].tap()
        XCTAssertTrue(app.navigationBars["Sidebar"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.switches["Downloads"].exists)
        app.navigationBars["Sidebar"].buttons.firstMatch.tap()
        selectDestination("Home")
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].waitForExistence(timeout: 5))
        app.terminate()
        app.launch()
        XCTAssertTrue(app.staticTexts["Connect Media Server"].waitForExistence(timeout: 20))
        app.buttons["Close"].tap()
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].waitForExistence(timeout: 5))
        if UIDevice.current.userInterfaceIdiom == .phone {
            selectDestination("Settings")
            XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
            for title in ["Playback", "Audio & Subtitles", "Appearance"] {
                app.buttons[title].tap()
                XCTAssertTrue(app.navigationBars[title].waitForExistence(timeout: 5))
                app.navigationBars[title].buttons.firstMatch.tap()
                XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
            }
            selectDestination("Home")
            selectDestination("Settings")
            XCTAssertTrue(app.buttons["Playback"].waitForExistence(timeout: 5))
        }
        XCTAssertEqual(app.state, .runningForeground)
    }
}
