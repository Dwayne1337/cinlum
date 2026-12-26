import XCTest
import UIKit

private extension XCUIElement {
    // XCTest waits roughly a second before evaluating its first predicate.
    // Keep the full wait for views that are still transitioning.
    @MainActor
    func existsWithin(_ timeout: TimeInterval) -> Bool {
        exists || waitForExistence(timeout: timeout)
    }
}

/// Runs on a newly created Simulator. No media account or network fixture is needed.
final class FirstLaunchTests: XCTestCase {
    @MainActor
    func testProviderFormsAndNavigationSurviveRelaunch() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments += ["-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        let transition: TimeInterval = 15
        func tap(_ element: XCUIElement, file: StaticString = #filePath, line: UInt = #line) {
            XCTAssertTrue(element.existsWithin(transition), file: file, line: line)
            XCTAssertTrue(element.isHittable || element.wait(for: \.isHittable, toEqual: true, timeout: transition),
                          file: file, line: line)
            element.tap()
        }

        func selectProvider(_ name: String, from previous: String) {
            let buttons = app.segmentedControls.buttons
            let provider = buttons[name]
            tap(provider)
            // On a cold iPad the sheet can swallow the first tap. Only repeat
            // this idempotent selection if the original segment is still active.
            if !provider.wait(for: \.isSelected, toEqual: true, timeout: 5) {
                if buttons[previous].isSelected && !provider.isSelected {
                    tap(provider)
                }
                XCTAssertTrue(provider.wait(for: \.isSelected, toEqual: true, timeout: transition),
                              "Provider did not switch from \(previous) to \(name)")
            }
        }

        if UIDevice.current.userInterfaceIdiom == .phone {
            XCUIDevice.shared.orientation = .portrait
        }
        app.launch()
        if UIDevice.current.userInterfaceIdiom == .phone {
            XCTAssertTrue(app.images["Cinlum"].existsWithin(20))
            XCTAssertFalse(app.buttons["Cinlum profiles"].exists)
            let tabs = app.tabBars.firstMatch
            XCTAssertTrue(tabs.existsWithin(transition))
            let titles = ["Home", "Library", "Watchlist", "Search", "Settings"]
            XCTAssertEqual(tabs.buttons.allElementsBoundByIndex.map(\.label), titles)
            XCTAssertEqual(tabs.frame.maxY, app.frame.maxY, accuracy: 1)
            XCTAssertGreaterThanOrEqual(tabs.buttons["Settings"].frame.height, 44)
            tap(app.buttons["Add server"])
        }
        XCTAssertTrue(app.staticTexts["Connect Media Server"].existsWithin(20))
        XCTAssertTrue(app.buttons["Sign In with Plex"].existsWithin(transition))

        selectProvider("Jellyfin", from: "Plex")
        XCTAssertTrue(app.textFields["Server URL"].existsWithin(transition))
        XCTAssertTrue(app.textFields["Username"].exists)
        XCTAssertTrue(app.secureTextFields["Password"].exists)
        XCTAssertTrue(app.buttons["Quick Connect"].exists)
        XCTAssertFalse(app.buttons["Quick Connect"].isEnabled)
        XCTAssertGreaterThanOrEqual(app.buttons["Quick Connect"].frame.minY - app.buttons["Connect"].frame.maxY, 10)

        selectProvider("Emby", from: "Jellyfin")
        XCTAssertTrue(app.textFields["Server URL"].exists)
        XCTAssertTrue(app.buttons["Quick Connect"].waitForNonExistence(timeout: transition))
        tap(app.buttons["Close"])
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].existsWithin(transition))

        // The iPad sidebar exposes both the row text and its decorative icon as "Home".
        func destination(_ title: String) -> XCUIElement {
            UIDevice.current.userInterfaceIdiom == .pad ? app.staticTexts[title] : app.tabBars.buttons[title]
        }
        func heading(_ title: String) -> XCUIElement {
            UIDevice.current.userInterfaceIdiom == .pad ? app.navigationBars[title] : app.staticTexts["heading." + title]
        }
        func selectDestination(_ title: String) {
            tap(destination(title))
        }
        selectDestination("Watchlist")
        XCTAssertTrue(heading("Watchlist").existsWithin(transition))
        XCTAssertTrue(app.staticTexts["Connect Plex"].existsWithin(transition))
        if UIDevice.current.userInterfaceIdiom == .pad {
            selectDestination("Playlists")
            XCTAssertTrue(app.staticTexts["No Playlists"].existsWithin(transition))
        }
        if UIDevice.current.userInterfaceIdiom == .phone {
            defer { XCUIDevice.shared.orientation = .portrait }
            selectDestination("Library")
            tap(app.buttons["From Your Servers"])
            XCTAssertTrue(app.navigationBars["From Your Servers"].existsWithin(transition))
            tap(app.navigationBars["From Your Servers"].buttons.firstMatch)
            tap(app.buttons["Playlists"])
            XCTAssertTrue(app.staticTexts["No Playlists"].existsWithin(transition))
            tap(app.navigationBars["Playlists"].buttons.firstMatch)
            for orientation in [UIDeviceOrientation.landscapeLeft, .landscapeRight] {
                XCUIDevice.shared.orientation = orientation
                XCTAssertTrue(destination("Library").wait(for: \.isSelected, toEqual: true, timeout: transition))
                XCTAssertTrue(heading("Library").existsWithin(transition))
                let tabs = destination("Home").frame.union(destination("Settings").frame)
                XCTAssertGreaterThan(app.frame.width, app.frame.height)
                XCTAssertLessThan(heading("Library").frame.minX, app.frame.width * 0.2)
                XCTAssertEqual(tabs.midX, app.frame.midX, accuracy: 3)
                XCTAssertTrue(app.frame.contains(tabs))
                XCTAssertEqual(app.tabBars.firstMatch.frame.maxY, app.frame.maxY, accuracy: 1)
                // In compact height UIKit chooses a shorter, inline tab layout.
                selectDestination("Settings")
                XCTAssertTrue(heading("Settings").existsWithin(transition))
                selectDestination("Library")
                XCTAssertTrue(heading("Library").existsWithin(transition))
            }
            selectDestination("Search")
            XCTAssertTrue(heading("Search").existsWithin(transition))
            selectDestination("Home")
        }
        selectDestination("Settings")
        XCTAssertTrue(heading("Settings").existsWithin(transition))
        if UIDevice.current.userInterfaceIdiom == .phone {
            let last = app.buttons["Data & Backup"]
            app.swipeUp()
            tap(last)
            XCTAssertTrue(app.navigationBars["Data & Backup"].existsWithin(transition))
            tap(app.navigationBars["Data & Backup"].buttons.firstMatch)
            app.swipeDown()
        }
        tap(app.buttons["Home Screen"])
        XCTAssertTrue(app.navigationBars["Home Screen"].existsWithin(transition))
        XCTAssertFalse(app.switches["Featured Banner"].exists)
        tap(app.navigationBars["Home Screen"].buttons.firstMatch)
        tap(app.buttons["Sidebar"])
        XCTAssertTrue(app.navigationBars["Sidebar"].existsWithin(transition))
        XCTAssertTrue(app.switches["Downloads"].exists)
        tap(app.navigationBars["Sidebar"].buttons.firstMatch)
        selectDestination("Home")
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].existsWithin(transition))
        app.terminate()
        app.launch()
        if UIDevice.current.userInterfaceIdiom == .pad {
            XCTAssertTrue(app.staticTexts["Connect Media Server"].existsWithin(20))
            tap(app.buttons["Close"])
        }
        XCTAssertTrue(app.staticTexts["Welcome to Cinlum"].existsWithin(transition))
        if UIDevice.current.userInterfaceIdiom == .phone {
            selectDestination("Settings")
            XCTAssertTrue(heading("Settings").existsWithin(transition))
            for title in ["Playback", "Audio & Subtitles", "Appearance"] {
                tap(app.buttons[title])
                XCTAssertTrue(app.navigationBars[title].existsWithin(transition))
                tap(app.navigationBars[title].buttons.firstMatch)
                XCTAssertTrue(heading("Settings").existsWithin(transition))
            }
            selectDestination("Home")
            selectDestination("Settings")
            XCTAssertTrue(app.buttons["Playback"].existsWithin(transition))
        }
        XCTAssertEqual(app.state, .runningForeground)
    }
}
