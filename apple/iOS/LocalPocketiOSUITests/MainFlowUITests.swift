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

    /// Add › Reminders (demo lists): intro, choose lists, import; the reminders show up in
    /// Favorites. Expected: 9 open reminders imported, "Oat milk" listed in Favorites.
    /// Screenshots go to $LP_SHOTS when set (TEST_RUNNER_LP_SHOTS).
    // Case: in English, tap fab.add → add.reminders, then reminders.continue, then
    // reminders.import with the demo lists as chosen, then reminders.done; open the Groceries chip.
    // Expected: the choose step lists "Groceries" and the import button mentions 9; "Imported 9
    // reminders" is shown; a Groceries collection chip appears; in it "Oat milk" and "Coffee beans"
    // are listed.
    func testImportFromReminders() throws {
        let app = launch(["-AppleLanguages", "(en)", "-AppleLocale", "en_US"])
        let shots = ProcessInfo.processInfo.environment["LP_SHOTS"]
        func shot(_ name: String) {
            guard let dir = shots else { return }
            try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
        }
        let fab = app.buttons["fab.add"]
        XCTAssertTrue(fab.waitForExistence(timeout: 10))
        fab.tap()
        let row = app.buttons["add.reminders"]
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        if !row.isHittable { app.swipeUp() }
        shot("ios-reminders-0-add")
        row.tap()
        let cont = app.buttons["reminders.continue"]
        XCTAssertTrue(cont.waitForExistence(timeout: 5))
        shot("ios-reminders-1-intro")
        cont.tap()
        let importButton = app.buttons["reminders.import"]
        XCTAssertTrue(importButton.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Groceries"].exists)
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Import 9 reminders")).firstMatch.exists
                      || importButton.label.contains("9"), importButton.label)
        shot("ios-reminders-2-choose")
        importButton.tap()
        let done = app.buttons["reminders.done"]
        XCTAssertTrue(done.waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["Imported 9 reminders"].exists)
        shot("ios-reminders-3-done")
        done.tap()
        // The list is long (sample favorites + 9): open the new Groceries collection.
        let chip = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Groceries")).firstMatch
        XCTAssertTrue(chip.waitForExistence(timeout: 5))
        shot("ios-reminders-4-favorites")
        chip.tap()
        let milk = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Oat milk")).firstMatch
        XCTAssertTrue(milk.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "Coffee beans")).firstMatch.exists)
        shot("ios-reminders-5-groceries")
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

    /// Onboarding: Ask to join a nearby shared group (no password, no code).
    // Case: onboarding in English: Ask to join, type "Lin", Ask to join next to the MacBook Air; the mock accepts.
    // Expected: no "Scan a code" choice; the waiting sheet shows number 58, then "You joined the shared group on
    // MacBook Air"; Done shows the main screen's fab.add.
    func testOnboardingAskToJoin() {
        let app = launch(["-LPOnboarding", "YES", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"])
        XCTAssertTrue(app.buttons["onboarding.askToJoin"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["onboarding.scan"].exists)
        app.buttons["onboarding.askToJoin"].tap()
        let name = app.textFields["askJoin.name"]
        XCTAssertTrue(name.waitForExistence(timeout: 5))
        name.tap()
        name.typeText("Lin\n")
        let ask = app.buttons["askJoin.ask.demo-mac"]
        XCTAssertTrue(ask.waitForExistence(timeout: 8))
        XCTAssertFalse(app.buttons["askJoin.ask.demo-iphone"].exists)
        ask.tap()
        XCTAssertEqual(app.staticTexts["invite.number"].firstMatch.label, "Number 58")
        let result = app.staticTexts["asking.result"]
        XCTAssertTrue(result.waitForExistence(timeout: 10))
        XCTAssertEqual(result.label, "You joined the shared group on MacBook Air")
        app.buttons["asking.done"].tap()
        XCTAssertTrue(app.buttons["fab.add"].waitForExistence(timeout: 5))
    }
}
