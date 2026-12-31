import XCTest

/// Edits a saved text with the real keyboard: focus, cursor, Esc and ⌘↩ in the panel and expanded.
/// Runs on MockCore (`-LPMock YES`).
final class TextEditingUITests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app.launchArguments = ["-LPMock", "YES", "-LPSubscription", "active", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.activate()
        XCTAssertTrue(app.windows.firstMatch.waitForExistence(timeout: 15))
        app.typeKey("1", modifierFlags: .command)
        XCTAssertTrue(row("School pickup").waitForExistence(timeout: 10))
    }

    override func tearDown() { app.terminate() }

    private var title: XCUIElement { app.textFields["Title"].firstMatch }
    private var editor: XCUIElement { app.textViews["detail.bodyEditor"].firstMatch }
    private func button(_ label: String) -> XCUIElement { app.buttons[label].firstMatch }

    private func row(_ label: String) -> XCUIElement {
        app.outlines["Favorites"].staticTexts.matching(NSPredicate(format: "value CONTAINS %@", ", " + label + ", ")).firstMatch
    }

    private func select(_ label: String) {
        row(label).click()
        wait(title, "value == %@", label)
    }

    private func wait(_ element: XCUIElement, _ format: String, _ value: String, file: StaticString = #filePath, line: UInt = #line) {
        let done = expectation(for: NSPredicate(format: format, value), evaluatedWith: element)
        XCTAssertEqual(XCTWaiter.wait(for: [done], timeout: 5), .completed, "\(format) “\(value)”, is “\(element.value ?? "nothing")”", file: file, line: line)
    }

    // Case: Edit text on "School pickup" and type without clicking; Expand and type on; Esc; type on;
    // click another row and come back; ⌘↩.
    // Expected: each piece lands at the end of the last one, Esc only collapses, the unsaved text is
    // there after coming back, ⌘↩ closes the editor and shows the new text.
    func testTypeExpandEscapeComeBackAndSave() {
        select("School pickup")
        button("Edit text").click()
        XCTAssertTrue(editor.waitForExistence(timeout: 5))
        app.typeKey("a", modifierFlags: .command)
        app.typeText("Gate")
        wait(editor, "value == %@", "Gate")
        wait(title, "value == %@", "School pickup")   // once the title had the keyboard and was replaced
        button("Expand").click()
        XCTAssertTrue(button("Collapse").waitForExistence(timeout: 5))
        XCTAssertGreaterThan(editor.frame.width, 700)
        Thread.sleep(forTimeInterval: 0.5)
        app.typeText(" C")
        wait(editor, "value == %@", "Gate C")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(button("Expand").waitForExistence(timeout: 5))
        Thread.sleep(forTimeInterval: 0.5)
        app.typeText("!")
        wait(editor, "value == %@", "Gate C!")
        select("Uniform pricing")
        XCTAssertFalse(editor.exists)
        select("School pickup")
        XCTAssertTrue(editor.waitForExistence(timeout: 5))
        wait(editor, "value == %@", "Gate C!")
        editor.click()
        app.typeKey(.return, modifierFlags: .command)
        XCTAssertTrue(editor.waitForNonExistence(timeout: 5))
        Thread.sleep(forTimeInterval: 0.7)
        app.typeText("x")   // goes to the list, not into the title
        wait(title, "value == %@", "School pickup")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "value == %@", "Gate C!")).firstMatch.waitForExistence(timeout: 5))
    }

    // Case: unsaved text in "School pickup", another row selected; type "school pick" slowly in the search field, which selects "School pickup".
    // Expected: every letter lands in the search field, the unsaved text stays as it was.
    func testSearchKeepsTheKeyboard() {
        select("School pickup")
        button("Edit text").click()
        XCTAssertTrue(editor.waitForExistence(timeout: 5))
        app.typeKey("a", modifierFlags: .command)
        app.typeText("Gate")
        wait(editor, "value == %@", "Gate")
        select("Uniform pricing")
        app.typeKey("f", modifierFlags: .command)
        app.typeText("school ")
        Thread.sleep(forTimeInterval: 1)
        app.typeText("pick")
        XCTAssertTrue(editor.waitForExistence(timeout: 5))
        wait(editor, "value == %@", "Gate")
        let search = app.textFields.matching(NSPredicate(format: "value == %@", "school pick")).firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
    }

    // Case: Expand without editing, press Delete and Down, then Esc.
    // Expected: no question about deleting, "School pickup" is still selected, Esc shows the list again.
    func testKeysDoNotReachTheCoveredList() {
        select("School pickup")
        button("Expand").click()
        XCTAssertTrue(button("Collapse").waitForExistence(timeout: 5))
        app.typeKey(.delete, modifierFlags: [])
        app.typeKey(.downArrow, modifierFlags: [])
        XCTAssertFalse(app.sheets.firstMatch.waitForExistence(timeout: 1))
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(button("Expand").waitForExistence(timeout: 5))
        wait(title, "value == %@", "School pickup")
    }
}
