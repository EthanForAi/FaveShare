import XCTest

/// Favorites › press and hold a row › Move to (mock core, sample library).
final class MoveToUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-LPMock", "YES", "-LPNoClipboardCheck", "YES", "-LPSimulateMac", "YES",
                               "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        XCTAssertTrue(app.buttons["chip.all"].waitForExistence(timeout: 10))
        return app
    }

    private func row(_ app: XCUIApplication) -> XCUIElement { app.buttons["favorite.row.f\(String(repeating: "0", count: 30))1"].firstMatch }
    private func chip(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", name + ",")).firstMatch
    }
    /// The toast is up for 2.6 s and closing a menu takes over a second of it, so look at once:
    /// `waitForExistence` alone looks for the first time a second later.
    private func toastShows(_ app: XCUIApplication, _ text: String) -> Bool {
        let t = app.staticTexts[text]
        return t.exists || t.waitForExistence(timeout: 2)
    }
    private func shoot(_ app: XCUIApplication, _ name: String) {
        let s = XCTAttachment(screenshot: app.screenshot()); s.name = name; s.lifetime = .keepAlways; add(s)
    }

    // Case: "School pickup" (in School): press and hold › Move to › Recipes.
    // Expected: the menu lists Unsorted and every collection, School can't be picked; toast "Moved to “Recipes”";
    // the row is listed under the Recipes chip and no longer under School.
    func testMoveFromTheRowMenu() {
        let app = launch()
        XCTAssertTrue(row(app).waitForExistence(timeout: 5))
        row(app).press(forDuration: 1.2)
        let move = app.buttons["Move to"]
        XCTAssertTrue(move.waitForExistence(timeout: 5))
        shoot(app, "row-menu")
        move.tap()
        let recipes = app.buttons["Recipes"]
        XCTAssertTrue(recipes.waitForExistence(timeout: 5))
        shoot(app, "move-to")
        for n in ["Unsorted", "Photos", "Tech help"] { XCTAssertTrue(app.buttons[n].isEnabled, n) }
        XCTAssertFalse(app.buttons["School"].isEnabled, "already in School")
        recipes.tap()
        XCTAssertTrue(toastShows(app, "Moved to “Recipes”"))
        shoot(app, "moved")
        chip(app, "School").tap()
        XCTAssertTrue(row(app).waitForNonExistence(timeout: 5))
        chip(app, "Recipes").tap()
        XCTAssertTrue(row(app).waitForExistence(timeout: 5))
    }

    // Case: open "School pickup", Collection row › Photos.
    // Expected: toast "Moved to “Photos”"; the Collection row says Photos.
    func testMoveFromTheDetailScreen() {
        let app = launch()
        XCTAssertTrue(row(app).waitForExistence(timeout: 5))
        row(app).tap()
        let picker = app.buttons["Collection: School"]
        XCTAssertTrue(picker.waitForExistence(timeout: 5))
        for _ in 0..<4 where !picker.isHittable { app.swipeUp() }
        picker.tap()
        let photos = app.buttons["Photos"]
        XCTAssertTrue(photos.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["School"].isEnabled)
        photos.tap()
        XCTAssertTrue(toastShows(app, "Moved to “Photos”"))
        XCTAssertTrue(app.buttons["Collection: Photos"].waitForExistence(timeout: 5))
    }
}
