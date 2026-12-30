import XCTest

/// Press and hold a collection chip in Favorites: the menu must act on that chip's collection.
/// Bug 2026-12-25: the chips share one List row, so a chip opened another collection's menu and
/// "Share with team" shared a collection the user had not touched.
final class CollectionChipMenuUITests: XCTestCase {
    /// The sample library's collections, in chip order.
    private static let names = ["Photos", "Recipes", "School", "Tech help"]

    override func setUp() { continueAfterFailure = true }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-LPMock", "YES", "-LPNoClipboardCheck", "YES", "-LPSimulateMac", "YES",
                               "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        XCTAssertTrue(app.buttons["chip.all"].waitForExistence(timeout: 10))
        return app
    }

    private func chip(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", name + ",")).firstMatch
    }

    /// Scrolls the chip row (not the page) until the whole chip is on screen.
    private func reveal(_ c: XCUIElement, in app: XCUIApplication) {
        let row = app.buttons["chip.all"].frame.midY
        let width = app.frame.width
        for _ in 0..<8 where c.frame.maxX > width - 8 || c.frame.minX < 8 {
            let left = c.frame.maxX > width - 8
            let from = app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: left ? width * 0.7 : width * 0.3, dy: row))
            let to = app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: left ? width * 0.35 : width * 0.65, dy: row))
            from.press(forDuration: 0.05, thenDragTo: to)
        }
    }

    private func isTeam(_ app: XCUIApplication, _ name: String) -> Bool {
        chip(app, name).label.contains("Shared with your team")
    }

    /// The team mark on the chip is the result to check: the toast is gone after 2.6 s, too soon for a busy machine.
    private func waitForTeam(_ app: XCUIApplication, _ name: String, _ team: Bool) {
        let format = team ? "label CONTAINS %@" : "NOT (label CONTAINS %@)"
        let done = expectation(for: NSPredicate(format: format, "Shared with your team"), evaluatedWith: chip(app, name))
        wait(for: [done], timeout: 10)
    }

    private func shot(_ name: String) {
        let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        a.name = name
        a.lifetime = .keepAlways
        add(a)
    }

    private func hold(_ name: String, in app: XCUIApplication) {
        let c = chip(app, name)
        reveal(c, in: app)
        c.press(forDuration: 1.0)
    }

    // Case: all collections Only me; from the last chip to the first, press and hold it, then "Share with team".
    // Then hold School › "Make Only me…" and confirm.
    // Expected: each menu is titled with the held collection; only the collections held so far have the team mark; the confirmation names School, and only School goes back to Only me.
    func testMenuActsOnTheHeldCollection() {
        let app = launch()
        var shared: Set<String> = []
        for name in Self.names.reversed() {
            hold(name, in: app)
            let share = app.buttons["Share with team"]
            guard share.waitForExistence(timeout: 5) else { return XCTFail("no Share with team for \(name)") }
            XCTAssertTrue(app.staticTexts[name].exists, "the menu is titled \(name)")
            if name == "School" { shot("hold-school") }
            share.tap()
            shared.insert(name)
            waitForTeam(app, name, true)
            for other in Self.names { XCTAssertEqual(isTeam(app, other), shared.contains(other), "held \(name), checked \(other)") }
        }
        shot("all-shared")
        hold("School", in: app)
        let stop = app.buttons["Make Only me…"]
        guard stop.waitForExistence(timeout: 5) else { return XCTFail("no Make Only me… for School") }
        stop.tap()
        XCTAssertTrue(app.staticTexts["Stop sharing “School” with your team?"].waitForExistence(timeout: 5))
        app.buttons["Make Only me"].tap()
        waitForTeam(app, "School", false)
        for other in Self.names { XCTAssertEqual(isTeam(app, other), other != "School", other) }
    }

    // Case: tap Recipes, hold Photos and dismiss its menu, then tap Recipes again.
    // Expected: a tap selects only that chip and opens no menu; holding another chip does not change
    // the selection; a second tap goes back to All.
    func testTapStillSelectsAndHoldDoesNot() {
        let app = launch()
        chip(app, "Recipes").tap()
        XCTAssertTrue(chip(app, "Recipes").isSelected)
        XCTAssertFalse(app.buttons["chip.all"].isSelected)
        XCTAssertFalse(app.buttons["Share with team"].exists)
        hold("Photos", in: app)
        XCTAssertTrue(app.buttons["Share with team"].waitForExistence(timeout: 5))
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.85)).tap()
        XCTAssertTrue(app.buttons["Share with team"].waitForNonExistence(timeout: 5))
        XCTAssertTrue(chip(app, "Recipes").isSelected)
        XCTAssertFalse(chip(app, "Photos").isSelected)
        chip(app, "Recipes").tap()
        XCTAssertTrue(app.buttons["chip.all"].isSelected)
    }
}
