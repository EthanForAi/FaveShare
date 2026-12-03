import XCTest

/// History → Favorites on the simulator (mock core): star off/on, Select mode, long-press "Save to collection".
final class HistoryFavoritesUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-LPMock", "YES", "-LPNoClipboardCheck", "YES", "-LPSimulateMac", "YES", "-LPMockHistory", "YES",
                               "-LPScreen", "history", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        return app
    }

    private func starsOn(_ app: XCUIApplication) -> XCUIElementQuery {
        app.buttons.matching(NSPredicate(format: "identifier == 'history.star' AND label == 'Remove from Favorites'"))
    }

    private func favoriteRow(_ app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "pie recipe")).firstMatch
    }

    // Case: History's text clip: tap its star, open Favorites, back to History, tap the star (now on), open Favorites.
    // Expected: star becomes "Remove from Favorites" and the clip is a Favorites row; tapping again shows
    // "Removed from Favorites", the star goes back to "Save to Favorites" and the Favorites row disappears.
    func testStarOffAndOnReflectsInFavorites() {
        let app = launch()
        let star = app.buttons.matching(identifier: "history.star").firstMatch
        XCTAssertTrue(star.waitForExistence(timeout: 10))
        XCTAssertEqual(star.label, "Save to Favorites")
        star.tap()
        XCTAssertTrue(starsOn(app).firstMatch.waitForExistence(timeout: 5))
        app.tabBars.buttons["Favorites"].tap()
        XCTAssertTrue(favoriteRow(app).waitForExistence(timeout: 5))
        app.tabBars.buttons["History"].tap()
        starsOn(app).firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Removed from Favorites"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "identifier == 'history.star' AND label == 'Save to Favorites'")).firstMatch.waitForExistence(timeout: 5))
        app.tabBars.buttons["Favorites"].tap()
        let gone = NSPredicate(format: "exists == false")
        expectation(for: gone, evaluatedWith: favoriteRow(app))
        waitForExpectations(timeout: 5)
    }

    // Case: Select → "1 selected"… select the text clip and the downloaded photo (rows 0 and 2) → Save to collection › Recipes.
    // Expected: header "2 selected"; toast "2 saved to “Recipes”"; Select mode ends (Select button back); two stars on.
    func testSelectTwoAndSaveToCollection() {
        let app = launch()
        let select = app.buttons["history.select"]
        XCTAssertTrue(select.waitForExistence(timeout: 10))
        select.tap()
        let rows = app.buttons.matching(identifier: "history.selectRow")
        XCTAssertTrue(rows.element(boundBy: 2).waitForExistence(timeout: 5))
        rows.element(boundBy: 0).tap()
        rows.element(boundBy: 2).tap()
        XCTAssertTrue(app.staticTexts["2 selected"].waitForExistence(timeout: 5))
        let shot = XCTAttachment(screenshot: app.screenshot()); shot.name = "select-mode"; shot.lifetime = .keepAlways; add(shot)
        app.buttons["history.saveToCollection"].tap()
        let recipes = app.buttons["Recipes"]
        XCTAssertTrue(recipes.waitForExistence(timeout: 5))
        recipes.tap()
        XCTAssertTrue(app.staticTexts["2 saved to “Recipes”"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["history.select"].waitForExistence(timeout: 5))
        let two = NSPredicate(format: "count == 2")
        expectation(for: two, evaluatedWith: starsOn(app))
        waitForExpectations(timeout: 5)
    }

    // Case: long-press the text clip → Save to collection › School.
    // Expected: toast "Saved to “School”"; its star is on.
    func testLongPressSaveToCollection() {
        let app = launch()
        let text = app.staticTexts["Can you send me the pie recipe?"].firstMatch
        XCTAssertTrue(text.waitForExistence(timeout: 10))
        text.press(forDuration: 1.2)
        let menu = app.buttons["Save to collection"]
        XCTAssertTrue(menu.waitForExistence(timeout: 5))
        menu.tap()
        let shot = XCTAttachment(screenshot: app.screenshot()); shot.name = "long-press-menu"; shot.lifetime = .keepAlways; add(shot)
        let school = app.buttons["School"]
        XCTAssertTrue(school.waitForExistence(timeout: 5))
        school.tap()
        XCTAssertTrue(app.staticTexts["Saved to “School”"].waitForExistence(timeout: 5))
        XCTAssertTrue(starsOn(app).firstMatch.waitForExistence(timeout: 5))
    }
}
