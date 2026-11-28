import XCTest

/// Clicks Favorites rows one after another, the way a person does, and checks that the detail panel
/// follows each click quickly. Runs on MockCore (`-LPMock YES`).
final class FavoritesSelectionUITests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = true
        app.launchArguments = ["-LPMock", "YES", "-LPSubscription", "active", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.activate()
    }

    override func tearDown() {
        app.terminate()
    }

    /// The detail panel's title field.
    private var detailTitle: XCUIElement { app.textFields["Title"].firstMatch }

    private func row(_ label: String) -> XCUIElement {
        app.outlines["Favorites"].staticTexts.matching(NSPredicate(format: "value CONTAINS %@", ", " + label + ", ")).firstMatch
    }

    /// Seconds until the detail panel shows `title` (or nil after 4 s).
    @discardableResult
    private func waitForDetail(_ title: String, file: StaticString = #filePath, line: UInt = #line) -> Double? {
        let start = Date()
        let deadline = start.addingTimeInterval(4)
        while Date() < deadline {
            if detailTitle.exists, (detailTitle.value as? String) == title { return Date().timeIntervalSince(start) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        }
        XCTFail("Detail panel shows “\(detailTitle.value as? String ?? "nothing")”, expected “\(title)”", file: file, line: line)
        return nil
    }

    // Case: on MockCore, click 8 Favorites rows one by one (two rounds), then all quickly in reverse,
    // then press Down arrow twice.
    // Expected: the detail panel's Title field shows each clicked title within 4 s; after the fast
    // clicks it shows the first title; the arrows move it to the second, then the third.
    func testClickingFavoritesOneAfterAnother() {
        XCTAssertTrue(app.windows.firstMatch.waitForExistence(timeout: 15))
        app.typeKey("1", modifierFlags: .command)   // View › Favorites

        let titles = ["School pickup", "Uniform price list 2026 Q4.pdf", "School play.mp4", "Birthday banner.png",
                      "Grandma's apple pie", "红烧肉（外婆版）", "Uniform pricing", "Restart the router"]
        guard row(titles[0]).waitForExistence(timeout: 10) else {
            let shot = XCTAttachment(screenshot: app.screenshot()); shot.lifetime = .keepAlways; add(shot)
            print("UI-TREE-BEGIN\n" + String(app.windows.firstMatch.debugDescription.prefix(8000)) + "\nUI-TREE-END")
            XCTFail("Favorites rows not found"); return
        }

        // One by one, waiting for each.
        for round in 0..<2 {
            for t in titles where row(t).exists {
                row(t).click()
                if let s = waitForDetail(t) { print("CLICK round \(round) “\(t)”: \(String(format: "%.2f", s)) s") }
            }
        }

        // Quickly, without waiting: the panel must land on the last one.
        for t in titles.reversed() where row(t).exists { row(t).click() }
        waitForDetail(titles[0])

        // Arrow keys.
        app.typeKey(.downArrow, modifierFlags: [])
        waitForDetail(titles[1])
        app.typeKey(.downArrow, modifierFlags: [])
        waitForDetail(titles[2])
    }
}

/// Same clicking, on the real Rust core with real image files. Seed a library with the `lp` CLI
/// (texts + front.jpg + back.jpg + "Wi-Fi password", "Storage note", "ID number") and pass its folder in
/// LP_UITEST_LIBRARY (TEST_RUNNER_LP_UITEST_LIBRARY for xcodebuild); the test runs on a copy.
final class FavoritesSelectionRealCoreUITests: XCTestCase {
    private let app = XCUIApplication()

    override func setUpWithError() throws {
        continueAfterFailure = true
        guard let seed = ProcessInfo.processInfo.environment["LP_UITEST_LIBRARY"] else {
            throw XCTSkip("Set LP_UITEST_LIBRARY to a seeded data folder")
        }
        let dir = NSTemporaryDirectory() + "lp-uitest-\(UUID().uuidString)"
        try FileManager.default.copyItem(atPath: seed, toPath: dir)
        app.launchArguments = ["-LPDataDir", dir, "-LPDeviceName", "UITest Mac", "-LPSubscription", "active",
                               "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        app.activate()
    }

    override func tearDown() { app.terminate() }

    private var detailTitle: XCUIElement { app.textFields["Title"].firstMatch }

    private func row(_ label: String) -> XCUIElement {
        app.outlines["Favorites"].staticTexts.matching(NSPredicate(format: "value CONTAINS %@", label)).firstMatch
    }

    @discardableResult
    private func waitForDetail(_ title: String, timeout: Double = 6, file: StaticString = #filePath, line: UInt = #line) -> Double? {
        let start = Date()
        while Date().timeIntervalSince(start) < timeout {
            if detailTitle.exists, (detailTitle.value as? String) == title { return Date().timeIntervalSince(start) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.03))
        }
        XCTFail("Detail panel shows “\(detailTitle.value as? String ?? "nothing")”, expected “\(title)”", file: file, line: line)
        return nil
    }

    // Case: on the real core with a seeded library (LP_UITEST_LIBRARY, skipped if unset), click 5 rows
    // in turn for 3 rounds.
    // Expected: the detail Title shows each clicked title within 6 s (times are only printed).
    func testClickingRealFavoritesOneAfterAnother() throws {
        XCTAssertTrue(app.windows.firstMatch.waitForExistence(timeout: 20))
        app.typeKey("1", modifierFlags: .command)
        let titles = ["Wi-Fi password", "back.jpg", "front.jpg", "ID number", "Storage note"]
        guard row(titles[0]).waitForExistence(timeout: 10) else {
            print("UI-TREE-BEGIN\n" + String(app.windows.firstMatch.debugDescription.prefix(6000)) + "\nUI-TREE-END")
            XCTFail("rows not found"); return
        }
        for round in 0..<3 {
            for t in titles {
                let start = Date()
                row(t).click()
                let clickTime = Date().timeIntervalSince(start)
                if let s = waitForDetail(t) {
                    print("REAL round \(round) “\(t)”: click \(String(format: "%.2f", clickTime)) s, panel +\(String(format: "%.2f", s)) s")
                }
            }
        }
        let shot = XCTAttachment(screenshot: app.screenshot()); shot.lifetime = .keepAlways; add(shot)
    }
}

/// The user's case: a "个人" collection with an image, a short text and a long text, Chinese UI.
/// Click the image, then the short text, then the long (last) one. LP_UITEST_LIBRARY2 = seeded folder.
final class FavoritesLastRowUITests: XCTestCase {
    private let app = XCUIApplication()

    override func setUpWithError() throws {
        continueAfterFailure = true
        guard let seed = ProcessInfo.processInfo.environment["LP_UITEST_LIBRARY2"] else { throw XCTSkip("Set LP_UITEST_LIBRARY2") }
        let dir = NSTemporaryDirectory() + "lp-uitest-\(UUID().uuidString)"
        try FileManager.default.copyItem(atPath: seed, toPath: dir)
        app.launchArguments = ["-LPDataDir", dir, "-LPDeviceName", "UITest Mac", "-LPSubscription", "active",
                               "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launch()
        app.activate()
    }

    override func tearDown() { app.terminate() }

    private var detailTitle: XCUIElement { app.textFields["标题"].firstMatch }
    private func row(_ s: String) -> XCUIElement {
        app.outlines["收藏"].staticTexts.matching(NSPredicate(format: "value CONTAINS %@", s)).firstMatch
    }
    private func selected(_ s: String) -> Bool {
        app.outlines["收藏"].outlineRows.matching(NSPredicate(format: "selected == true")).staticTexts
            .matching(NSPredicate(format: "value CONTAINS %@", s)).count > 0
    }

    // Case: Chinese UI with a seeded "个人" collection (LP_UITEST_LIBRARY2, skipped if unset); for two
    // text rows, click the icon, title, subtitle, middle and right part after reselecting 正面.jpg.
    // Expected: each click selects the clicked row within 1.5 s.
    func testClickingTheLastRow() throws {
        XCTAssertTrue(app.windows.firstMatch.waitForExistence(timeout: 20))
        let sidebar = app.outlines["边栏"].staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "个人")).firstMatch
        XCTAssertTrue(sidebar.waitForExistence(timeout: 10))
        sidebar.click()
        guard row("正面.jpg").waitForExistence(timeout: 10) else { XCTFail("rows not found"); return }

        func reset() {   // select 正面.jpg by its empty right part
            row("正面.jpg").coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.5)).click()
            _ = waitSelected("正面.jpg")
        }
        func waitSelected(_ s: String) -> Bool {
            let start = Date()
            while Date().timeIntervalSince(start) < 1.5, !selected(s) { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
            return selected(s)
        }
        let spots: [(String, CGFloat, CGFloat)] = [
            ("icon", 0.03, 0.5), ("title", 0.2, 0.2), ("subtitle", 0.2, 0.85), ("middle", 0.6, 0.5), ("right", 0.8, 0.5)]
        for s in ["敲敲身份证号码", "相比上次"] {
            for (name, dx, dy) in spots {
                reset()
                row(s).coordinate(withNormalizedOffset: CGVector(dx: dx, dy: dy)).click()
                let ok = waitSelected(s)
                print("SPOT “\(s)” \(name): selected=\(ok)")
                XCTAssertTrue(ok, "Clicking the \(name) of “\(s)” didn't select it")
            }
        }
    }
}
