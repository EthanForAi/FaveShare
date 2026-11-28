import XCTest

/// Clicks History rows one after another, the way a person does, and checks that the side panel
/// follows the selection. Runs the app on MockCore (`-LPMock YES`): no real library, no Keychain.
final class HistorySelectionUITests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app.launchArguments = ["-LPMock", "YES", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.activate()
    }

    override func tearDown() {
        app.terminate()
    }

    /// Occurrences of `label` on screen: 1 = only the row, 2 = row + side panel.
    private func count(_ label: String) -> Int {
        app.staticTexts.matching(NSPredicate(format: "label == %@ OR value == %@", label, label)).count
            + app.links.matching(NSPredicate(format: "label == %@", label)).count
    }

    private func row(_ label: String) -> XCUIElement {
        // Since the UI overhaul a row shows its text as the value, not the label.
        app.staticTexts.matching(NSPredicate(format: "label == %@ OR value == %@", label, label)).firstMatch
    }

    private func waitFor(_ label: String, count expected: Int, file: StaticString = #filePath, line: UInt = #line) {
        let deadline = Date().addingTimeInterval(4)
        while Date() < deadline, count(label) != expected { RunLoop.current.run(until: Date().addingTimeInterval(0.1)) }
        XCTAssertEqual(count(label), expected, "“\(label)” shown \(count(label))×, expected \(expected)×", file: file, line: line)
    }

    // Case: open History (Cmd-2) in the mock app and click the "Happy birthday…", "ping 10.0.0.1" and recipe link rows in turn,
    // then back to "Thanks…" and two quick clicks to code and link.
    // Expected: each history row appears; with nothing selected "Thanks…" shows once; after each click the
    // clicked text shows twice (row + side panel) and the previously selected one once; finally link 2×, the others 1×.
    func testSelectingHistoryRowsOneAfterAnother() {
        XCTAssertTrue(app.windows.firstMatch.waitForExistence(timeout: 15))
        app.typeKey("2", modifierFlags: .command)   // View › History

        let thanks = "Happy birthday, Grandpa! We all miss you and can't wait to see you this summer."
        let code = "ping 10.0.0.1"
        let link = "https://example.com/recipes/lemon-drizzle"
        if !row(thanks).waitForExistence(timeout: 10) {
            print("UI-TREE-BEGIN\n" + String(app.debugDescription.prefix(6000)) + "\nUI-TREE-END")
            XCTFail("History rows not found")
            return
        }

        // The first row (the link) is selected to start with; this one shows only as a row.
        XCTAssertEqual(count(thanks), 1)

        row(thanks).click()
        waitFor(thanks, count: 2)

        row(code).click()
        waitFor(code, count: 2)
        waitFor(thanks, count: 1)

        row(link).click()
        waitFor(link, count: 2)
        waitFor(code, count: 1)

        // Back to the first one, then twice more in quick succession.
        row(thanks).click()
        waitFor(thanks, count: 2)
        row(code).click()
        row(link).click()
        waitFor(link, count: 2)
        waitFor(thanks, count: 1)
        waitFor(code, count: 1)
    }
}
