import XCTest

/// Main flows on the simulator with the in-memory core (`-LPMock YES`) and a simulated Mac.
final class MainFlowUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch(_ extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-LPMock", "YES", "-LPNoClipboardCheck", "YES", "-LPSimulateMac", "YES"] + extra
        app.launch()
        return app
    }

    /// TC21/TC29/TC30: open a favorite, tap Share, the system share sheet appears.
    // Case: mock core with a simulated Mac; tap the "Company intro" row, then detail.share.
    // Expected: the row appears within 10 s and the share button within 5 s; the system share sheet
    // (ActivityListView) appears within 8 s; its header shows exactly the favorite's text (the
    // Northwind Studio intro), and the sheet itself (not the detail screen's own Copy button) offers
    // the system Copy action.
    func testOpenFavoriteAndShare() {
        let app = launch()
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Company intro")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        let share = app.buttons["detail.share"]
        XCTAssertTrue(share.waitForExistence(timeout: 5))
        share.tap()
        let sheet = app.otherElements["ActivityListView"]
        XCTAssertTrue(sheet.waitForExistence(timeout: 8), "system share sheet is shown")
        let intro = "Northwind Studio designs and builds custom furniture for offices and homes. "
            + "We handle measuring, production and installation, usually within 3–4 weeks."
        let shared = sheet.descendants(matching: .any).matching(NSPredicate(format: "label == %@", intro)).firstMatch
        XCTAssertTrue(shared.waitForExistence(timeout: 5), "the sheet shares the favorite's text")
        let copyAction = sheet.cells.matching(NSPredicate(format: "label == %@", "Copy")).firstMatch
        XCTAssertTrue(copyAction.waitForExistence(timeout: 5), "the share sheet offers Copy")
    }

    /// A remote 486 MB video can't be shared before it is downloaded; the sheet explains why.
    // Case: open the remote "Product demo" video and tap detail.share.
    // Expected: "Not on this iPhone yet" is shown, and the blocked-share sheet shows its
    // share.blocked.download button.
    func testRemoteVideoShareIsBlockedUntilDownloaded() {
        let app = launch()
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Product demo")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        XCTAssertTrue(app.staticTexts["Not on this iPhone yet"].waitForExistence(timeout: 5))
        app.buttons["detail.share"].tap()
        XCTAssertTrue(app.buttons["share.blocked.download"].waitForExistence(timeout: 5))
    }

    /// Add a note through the composer; it shows up in Favorites.
    // Case: tap fab.add → add.note, type "Our studio is open Saturday 10–16." and tap compose.save.
    // Expected: a Favorites row whose label contains "Our studio is open" appears within 5 s.
    func testAddNoteViaComposer() {
        let app = launch()
        let fab = app.buttons["fab.add"]
        XCTAssertTrue(fab.waitForExistence(timeout: 10))
        fab.tap()
        let note = app.buttons["add.note"]
        XCTAssertTrue(note.waitForExistence(timeout: 5))
        note.tap()
        let body = app.textViews["compose.body"].exists ? app.textViews["compose.body"] : app.textFields["compose.body"]
        XCTAssertTrue(body.waitForExistence(timeout: 5))
        body.tap()
        body.typeText("Our studio is open Saturday 10–16.")
        app.buttons["compose.save"].tap()
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Our studio is open")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
    }

    /// TC45: the History tab has the system Paste button.
    // Case: open the History tab.
    // Expected: the History tab becomes selected; within 5 s the system Paste button with the
    // identifier history.paste appears, labelled "Paste", enabled and hittable; within 5 s the
    // banner text "Only on this iPhone. Star to keep and sync." is shown.
    func testHistoryHasPasteButton() {
        let app = launch()
        let tab = app.tabBars.buttons["History"]
        XCTAssertTrue(tab.waitForExistence(timeout: 10))
        tab.tap()
        XCTAssertTrue(tab.isSelected)
        let paste = app.buttons["history.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 5))
        XCTAssertEqual(paste.label, "Paste")
        XCTAssertTrue(paste.isEnabled)
        XCTAssertTrue(paste.isHittable)
        let banner = app.staticTexts.matching(NSPredicate(format: "label == %@", "Only on this iPhone. Star to keep and sync.")).firstMatch
        XCTAssertTrue(banner.waitForExistence(timeout: 5))
    }

    /// Onboarding: find the (simulated) Mac; a wrong group password shows the tries left; the
    /// code the Mac shows (no password) joins.
    // Case: onboarding in English: find the simulated Mac, try a wrong group password, then join
    // with the code "K7Q2-M9XD".
    // Expected: the found Mac appears; the wrong password shows a "tries left" text; the code join
    // shows onboarding.open, and opening shows the main screen's fab.add.
    func testOnboardingJoin() {
        // The assertions read English text ("tries left"), so run in English whatever the device uses.
        let app = launch(["-LPOnboarding", "YES", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"])
        XCTAssertTrue(app.buttons["onboarding.scan"].waitForExistence(timeout: 5))
        app.buttons["onboarding.findMac"].tap()
        app.buttons["onboarding.continue"].tap()
        let found = app.buttons["onboarding.found"].firstMatch
        XCTAssertTrue(found.waitForExistence(timeout: 8))
        found.tap()
        // Group password: a wrong one says how many tries are left.
        app.buttons["Group password"].tap()
        let field = app.textFields["password.field"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText("wrong-password")
        app.buttons["onboarding.join"].tap()
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "tries left")).firstMatch.waitForExistence(timeout: 5))
        // The code from the Mac (MockCore's demo invite) joins without the password.
        app.buttons["Code"].tap()
        let code = app.textFields["onboarding.deviceCode"]
        XCTAssertTrue(code.waitForExistence(timeout: 5))
        code.tap()
        code.typeText("K7Q2-M9XD")
        app.buttons["onboarding.join"].tap()
        XCTAssertTrue(app.buttons["onboarding.open"].waitForExistence(timeout: 8))
        app.buttons["onboarding.open"].tap()
        XCTAssertTrue(app.buttons["fab.add"].waitForExistence(timeout: 5))
    }
}
