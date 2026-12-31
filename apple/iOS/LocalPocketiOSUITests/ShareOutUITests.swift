import XCTest

/// Share out of History and Favorites on the simulator (mock core, `-LPMockHistory`): History has
/// "Can you send me the pie recipe?" (row 0), a 480 MB video still on "iPhone 17" (row 1) and a
/// downloaded photo from "iPhone 17" (row 2). Favorites has the mock library ("School pickup",
/// the remote "School play" video).
final class ShareOutUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private let pie = "Can you send me the pie recipe?"

    private func launch(history: Bool) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-LPMock", "YES", "-LPNoClipboardCheck", "YES", "-LPSimulateMac", "YES", "-LPMockHistory", "YES",
                               "-AppleLanguages", "(en)", "-AppleLocale", "en_US"] + (history ? ["-LPScreen", "history"] : [])
        app.launch()
        return app
    }

    private func sheet(_ app: XCUIApplication) -> XCUIElement { app.otherElements["ActivityListView"] }

    private func sheetShows(_ app: XCUIApplication, label: String) -> XCUIElement {
        sheet(app).descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
    }

    // Case: History, long-press the text clip → Share.
    // Expected: the system share sheet shows exactly "Can you send me the pie recipe?" and offers Copy.
    func testHistoryLongPressShareSharesTheText() {
        let app = launch(history: true)
        let text = app.staticTexts[pie].firstMatch
        XCTAssertTrue(text.waitForExistence(timeout: 10))
        text.press(forDuration: 1.2)
        let share = app.buttons["Share"]
        XCTAssertTrue(share.waitForExistence(timeout: 5))
        share.tap()
        XCTAssertTrue(sheet(app).waitForExistence(timeout: 8), "system share sheet is shown")
        XCTAssertTrue(sheetShows(app, label: pie).waitForExistence(timeout: 5), "the sheet shares the clip's text")
        XCTAssertTrue(sheet(app).cells.matching(NSPredicate(format: "label == %@", "Copy")).firstMatch.waitForExistence(timeout: 5))
    }

    // Case: Select → only the video still on "iPhone 17" (row 1).
    // Expected: Share is disabled (nothing here to share).
    // Case: then also the text (row 0) → Share.
    // Expected: Share enabled; the share sheet shows only the text (the video is left out).
    func testSelectionShareIsDisabledForAwayFilesAndSharesTheTextOnly() {
        let app = launch(history: true)
        let select = app.buttons["history.select"]
        XCTAssertTrue(select.waitForExistence(timeout: 10))
        select.tap()
        let rows = app.buttons.matching(identifier: "history.selectRow")
        XCTAssertTrue(rows.element(boundBy: 2).waitForExistence(timeout: 5))
        rows.element(boundBy: 1).tap()
        XCTAssertTrue(app.staticTexts["1 selected"].waitForExistence(timeout: 5))
        let share = app.buttons["history.shareSelected"]
        XCTAssertTrue(share.waitForExistence(timeout: 5))
        XCTAssertFalse(share.isEnabled)
        rows.element(boundBy: 0).tap()
        XCTAssertTrue(app.staticTexts["2 selected"].waitForExistence(timeout: 5))
        XCTAssertTrue(share.isEnabled)
        share.tap()
        XCTAssertTrue(sheet(app).waitForExistence(timeout: 8), "system share sheet is shown")
        XCTAssertTrue(sheetShows(app, label: pie).waitForExistence(timeout: 5), "the sheet shares the text")
    }

    // Case: History, long-press the video still on "iPhone 17" (the first file row).
    // Expected: no Share in its menu (only things that can be shared get one).
    func testHistoryNoShareForAFileStillOnAnotherDevice() {
        let app = launch(history: true)
        let files = app.buttons.matching(identifier: "history.open")
        XCTAssertTrue(files.element(boundBy: 1).waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["history.download"].exists, "the video is not here yet")
        files.element(boundBy: 0).press(forDuration: 1.2)
        let offered = app.buttons["Share"].waitForExistence(timeout: 3)
        if offered {   // seen once, on a slow machine at GitHub: the picture tells which row was held
            let picture = XCTAttachment(screenshot: app.screenshot())
            picture.lifetime = .keepAlways
            add(picture)
        }
        XCTAssertFalse(offered, "no Share for a file still on another device")
    }

    // Case: History, long-press the downloaded photo from "iPhone 17" (the second file row) → Share.
    // Expected: the system share sheet opens (the photo file is shared).
    func testHistoryShareOfADownloadedPhotoOpensTheShareSheet() {
        let app = launch(history: true)
        let files = app.buttons.matching(identifier: "history.open")
        XCTAssertTrue(files.element(boundBy: 1).waitForExistence(timeout: 10))
        files.element(boundBy: 1).press(forDuration: 1.2)
        let share = app.buttons["Share"]
        XCTAssertTrue(share.waitForExistence(timeout: 5))
        share.tap()
        XCTAssertTrue(sheet(app).waitForExistence(timeout: 8), "system share sheet is shown for the downloaded photo")
    }

    // Case: Favorites, long-press "School pickup" → Share.
    // Expected: the system share sheet shows exactly the note's text.
    func testFavoriteRowShareSharesTheText() {
        let app = launch(history: false)
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "School pickup")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.press(forDuration: 1.2)
        let share = app.buttons["Share"]
        XCTAssertTrue(share.waitForExistence(timeout: 5))
        share.tap()
        XCTAssertTrue(sheet(app).waitForExistence(timeout: 8), "system share sheet is shown")
        let intro = "Pickup is at 3:15 at the north gate. Grandma has the pickup card on Tuesdays and Thursdays, "
            + "and Leo has swimming on Fridays."
        XCTAssertTrue(sheetShows(app, label: intro).waitForExistence(timeout: 5), "the sheet shares the favorite's text")
    }

    // Case: Favorites, long-press the remote "School play" video → Share.
    // Expected: no system share sheet; the blocked-share sheet with its Download button.
    func testFavoriteRowShareOfARemoteVideoExplainsAndOffersDownload() {
        let app = launch(history: false)
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "School play")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.press(forDuration: 1.2)
        let share = app.buttons["Share"]
        XCTAssertTrue(share.waitForExistence(timeout: 5))
        share.tap()
        XCTAssertTrue(app.buttons["share.blocked.download"].waitForExistence(timeout: 5))
        XCTAssertFalse(sheet(app).exists)
    }
}
