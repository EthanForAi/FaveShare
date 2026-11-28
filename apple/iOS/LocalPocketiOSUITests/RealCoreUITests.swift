import XCTest

/// The app on the real Rust core with an empty temporary library (`-LPFreshData YES`, debug builds):
/// a fresh install opens onboarding for real; "This is my first device" creates a group; a note is
/// saved through the composer and listed with its count.
final class RealCoreUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    // Case: fresh real-core install; tap "This is my first device", create a group (no password asked),
    // open the app, add a note "Saved on the real core." through the composer.
    // Expected: onboarding appears unforced, "Your group is ready" shows, the empty library shows "No
    // favorites here", the saved note's row appears; the chips read exactly "All, 1" (selected) and
    // "Unsorted, 1"; exactly one favorite row is listed and it is the saved note.
    func testFreshInstallCreatesGroupAndSavesANote() {
        let app = XCUIApplication()
        app.launchArguments = ["-LPFreshData", "YES", "-LPNoClipboardCheck", "YES", "-LPSubscription", "active"]
        app.launch()

        // No group yet → onboarding, without any launch flag forcing it.
        let first = app.buttons["onboarding.firstDevice"]
        XCTAssertTrue(first.waitForExistence(timeout: 15))
        first.tap()
        let create = app.buttons["onboarding.create"]
        XCTAssertTrue(create.waitForExistence(timeout: 5))
        XCTAssertFalse(app.textFields["password.field"].exists)
        create.tap()
        XCTAssertTrue(app.staticTexts["Your group is ready"].waitForExistence(timeout: 10))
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
        for (id, label) in [("chip.all", "All, 1"), ("chip.unsorted", "Unsorted, 1")] {
            let chip = app.buttons[id]
            XCTAssertTrue(chip.waitForExistence(timeout: 5), id)
            let counted = expectation(for: NSPredicate(format: "label == %@", label), evaluatedWith: chip)
            wait(for: [counted], timeout: 5)
            XCTAssertEqual(chip.label, label)
        }
        XCTAssertTrue(app.buttons["chip.all"].isSelected)
        // Exactly one favorite is listed: the saved note.
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "favorite.row."))
        XCTAssertEqual(rows.count, 1)
        XCTAssertTrue(rows.firstMatch.label.contains("Saved on the real core."))
    }
}
