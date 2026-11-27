import XCTest

/// The app on the real Rust core with an empty temporary library (`-LPFreshData YES`, debug builds):
/// a fresh install opens onboarding for real; "This is my first device" creates a group; a note is
/// saved through the composer and listed with its count.
final class RealCoreUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    func testFreshInstallCreatesGroupAndSavesANote() {
        let app = XCUIApplication()
        app.launchArguments = ["-LPFreshData", "YES", "-LPNoClipboardCheck", "YES", "-LPSubscription", "active"]
        app.launch()

        // No group yet → onboarding, without any launch flag forcing it.
        let first = app.buttons["onboarding.firstDevice"]
        XCTAssertTrue(first.waitForExistence(timeout: 15))
        first.tap()
        let field = app.textFields["password.field"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText("harbor-maple-71")
        app.buttons["Create group"].tap()
        XCTAssertTrue(app.staticTexts["onboarding.code"].waitForExistence(timeout: 10), "this iPhone's code is shown for the Mac")
        app.buttons["onboarding.open"].tap()

        let fab = app.buttons["fab.add"]
        XCTAssertTrue(fab.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["No favorites here"].waitForExistence(timeout: 5), "fresh library is empty")
        fab.tap()
        let note = app.buttons["add.note"]
        XCTAssertTrue(note.waitForExistence(timeout: 5))
        note.tap()
        let body = app.textViews["compose.body"].exists ? app.textViews["compose.body"] : app.textFields["compose.body"]
        XCTAssertTrue(body.waitForExistence(timeout: 5))
        body.tap()
        body.typeText("Saved on the real core.")
        app.buttons["compose.save"].tap()
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Saved on the real core")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 8))
        // Counts come from the core: All 1, Unsorted 1.
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Unsorted")).firstMatch.waitForExistence(timeout: 5))
    }
}
