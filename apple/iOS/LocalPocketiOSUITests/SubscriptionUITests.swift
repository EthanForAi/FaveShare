import XCTest
import StoreKitTest

/// The subscription gate with StoreKit testing (`StoreKit/FaveShare.storekit`): without a
/// subscription + opens the paywall, and the paywall offers the free month and the price.
/// Demo library (`-LPMock`), real StoreKit check (`-LPSubscription store`).
final class SubscriptionUITests: XCTestCase {
    private var session: SKTestSession!

    override func setUpWithError() throws {
        continueAfterFailure = false
        session = try SKTestSession(configurationFileNamed: "FaveShare")
        session.resetToDefaultState()
        session.clearTransactions()
        session.disableDialogs = true      // purchases complete without the system sheet
    }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-LPMock", "YES", "-LPNoClipboardCheck", "YES", "-LPSimulateMac", "NO",
                               "-LPSubscription", "store", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        return app
    }

    // Case: the iOS app (mock core, StoreKit store, not subscribed) is launched and the + button is tapped.
    // Expected: the paywall text "Save once. Share anywhere." appears and no add.note button; a "FaveShare Monthly…" button
    // appears whose label contains "1 month free" (the purchase itself is not tested).
    func testWithoutSubscriptionAddOpensPaywallWithFreeMonth() throws {
        let app = launch()

        // Not subscribed: + opens the paywall, not the add sheet.
        let addButton = app.buttons["fab.add"]
        XCTAssertTrue(addButton.waitForExistence(timeout: 10))
        addButton.tap()
        XCTAssertTrue(app.staticTexts["Save once. Share anywhere."].waitForExistence(timeout: 10), "paywall is shown")
        XCTAssertFalse(app.buttons["add.note"].exists)

        // The App Store offer: price and the free month, from StoreKit.
        let offer = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "FaveShare Monthly")).firstMatch
        XCTAssertTrue(offer.waitForExistence(timeout: 15), "subscribe button with the price")
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = "paywall"
        shot.lifetime = .keepAlways
        add(shot)
        XCTAssertTrue(offer.label.contains("1 month free"), offer.label)

        // Completing a purchase needs a sandbox Apple Account sign-in; that part is checked in
        // TestFlight, not here.
    }
}
