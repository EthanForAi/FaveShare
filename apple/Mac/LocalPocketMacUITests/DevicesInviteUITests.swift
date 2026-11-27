import XCTest

/// Devices on MockCore (`-LPMock YES`, no real library, no Keychain): nearby invitations sent from
/// this Mac (new person, Add my device, declined, busy, cancelled), invitations arriving here
/// (`-LPIncomingInvite`), Stop syncing, and the subscription gate (`-LPSubscription inactive`).
/// These take over the mouse and keyboard: run them only when the Mac is free.
final class DevicesInviteUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    override func tearDown() {
        app.terminate()
    }

    private func launch(_ extra: [String]) {
        app.launchArguments = ["-LPMock", "YES", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"] + extra
        app.launch()
        app.activate()
        XCTAssertTrue(app.windows.firstMatch.waitForExistence(timeout: 15))
        app.typeKey("4", modifierFlags: .command)   // Go › Devices
    }

    /// Click `e` after scrolling it into view: the window size is shared with the installed app,
    /// so the Nearby section may start below the fold, and a click on a hidden button does nothing.
    private func reveal(_ e: XCUIElement) -> XCUIElement {
        let scroll = app.scrollViews.firstMatch
        var tries = 0
        while !e.isHittable, tries < 12, scroll.exists {
            scroll.scroll(byDeltaX: 0, deltaY: -150)
            tries += 1
        }
        XCTAssertTrue(e.isHittable, "\(e) is on screen")
        return e
    }

    private func text(_ s: String) -> XCUIElement {
        app.staticTexts.matching(NSPredicate(format: "label == %@ OR value == %@", s, s)).firstMatch
    }

    private func result() -> String {
        let r = app.staticTexts["inviting.result"]
        XCTAssertTrue(r.waitForExistence(timeout: 10), "invitation answered")
        return (r.value as? String).flatMap { $0.isEmpty ? nil : $0 } ?? r.label
    }

    // MARK: Sending

    func testInviteToSharedGroupEndsJoined() {
        // Case: the demo Mac (in a group) clicks Invite next to the nearby "iPhone 17"; the simulated phone accepts.
        // Expected: the waiting sheet shows the number 47, then "Anna's iPhone 17 joined your shared group"; Done closes it.
        launch(["-LPInviteOutcome", "joined"])
        let invite = app.buttons["nearby.invite.demo-iphone"]
        XCTAssertTrue(invite.waitForExistence(timeout: 10))
        reveal(invite).click()
        XCTAssertTrue(app.staticTexts["invite.number"].waitForExistence(timeout: 5))
        XCTAssertEqual(result(), "Anna's iPhone 17 joined your shared group")
        app.buttons["Done"].click()
        XCTAssertFalse(app.staticTexts["inviting.result"].waitForExistence(timeout: 2))
    }

    func testAddMyDeviceEndsJoinedAsMyDevice() {
        // Case: Add next to the nearby "iPhone 17" under My devices; accepted.
        // Expected: "My iPhone 17 is now one of your devices".
        launch(["-LPInviteOutcome", "joined"])
        let add = app.buttons["nearby.add.demo-iphone"]
        XCTAssertTrue(add.waitForExistence(timeout: 10))
        add.click()
        XCTAssertEqual(result(), "My iPhone 17 is now one of your devices")
    }

    func testDeclinedAndBusyOutcomes() {
        // Case: the simulated phone declines.
        // Expected: "iPhone 17 said no this time".
        launch(["-LPInviteOutcome", "declined"])
        reveal(app.buttons["nearby.invite.demo-iphone"]).click()
        XCTAssertEqual(result(), "iPhone 17 said no this time")
        app.terminate()
        // Case: the phone is answering another invitation.
        // Expected: "iPhone 17 is answering another invitation. Try again in a moment."
        launch(["-LPInviteOutcome", "busy"])
        reveal(app.buttons["nearby.invite.demo-iphone"]).click()
        XCTAssertEqual(result(), "iPhone 17 is answering another invitation. Try again in a moment.")
    }

    func testCancelInvitationBeforeAnswer() {
        // Case: Invite (default 2 s answer delay), then Cancel invitation at once.
        // Expected: the sheet closes and no answer appears afterwards.
        launch([])
        reveal(app.buttons["nearby.invite.demo-iphone"]).click()
        let cancel = app.buttons["inviting.cancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 5))
        cancel.click()
        XCTAssertFalse(app.staticTexts["inviting.result"].waitForExistence(timeout: 4))
    }

    // MARK: Receiving

    func testIncomingSharedGroupInviteAccepted() {
        // Case: a Mac without a group gets "Wen's iPhone invites you to join their shared group"; types "Lin" and accepts.
        // Expected: the prompt shows the Team (Wen, Anna) and the number; after Accept the group screen shows
        // (Stop syncing… is there).
        launch(["-LPMockNoGroup", "YES", "-LPIncomingInvite", "team"])
        let title = app.staticTexts["invite.title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertTrue(text("Wen's iPhone invites you to join their shared group").exists)
        XCTAssertTrue(app.staticTexts["invite.number"].exists)
        let name = app.textFields["invite.name"]
        name.click()
        name.typeText("Lin")
        app.buttons["invite.accept"].click()
        XCTAssertTrue(app.buttons["devices.leave"].waitForExistence(timeout: 10))
    }

    func testIncomingAddMyDeviceHasNoNameField() {
        // Case: an "Add my device" invitation from Wen's iPhone.
        // Expected: "Wen's iPhone wants to add this Mac as one of its own devices"; no name field; Accept links it.
        launch(["-LPMockNoGroup", "YES", "-LPIncomingInvite", "mine"])
        XCTAssertTrue(app.staticTexts["invite.title"].waitForExistence(timeout: 10))
        XCTAssertTrue(text("Wen's iPhone wants to add this Mac as one of its own devices").exists)
        XCTAssertFalse(app.textFields["invite.name"].exists)
        app.buttons["invite.accept"].click()
        XCTAssertTrue(app.buttons["devices.leave"].waitForExistence(timeout: 10))
    }

    func testIncomingInviteDeclinedKeepsStartScreen() {
        // Case: the invitation is declined.
        // Expected: the prompt closes; the start screen (Create / join cards) stays.
        launch(["-LPMockNoGroup", "YES", "-LPIncomingInvite", "team"])
        XCTAssertTrue(app.buttons["invite.decline"].waitForExistence(timeout: 10))
        app.buttons["invite.decline"].click()
        XCTAssertFalse(app.staticTexts["invite.title"].waitForExistence(timeout: 2))
        XCTAssertTrue(text("Or join a group you already have").waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["devices.leave"].exists)
    }

    // MARK: Leaving

    func testStopSyncingShowsStartScreen() {
        // Case: Stop syncing… then confirm.
        // Expected: the start screen with "Or join a group you already have" and no Stop syncing button.
        launch([])
        let leave = app.buttons["devices.leave"]
        XCTAssertTrue(leave.waitForExistence(timeout: 10))
        leave.click()
        // The confirmation is a sheet; its button also appears in the Touch Bar, which cannot be
        // clicked, so look inside the sheet only.
        let confirm = app.sheets.buttons["Stop syncing"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.click()
        XCTAssertTrue(text("Or join a group you already have").waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["devices.leave"].exists)
    }

    // MARK: Subscription gate

    func testLapsedSubscriptionShowsBannerAndPaywallOnInvite() {
        // Case: App Store state forced inactive; Devices; click Invite.
        // Expected: the "Sync is paused." banner; the subscription sheet opens instead of the invitation.
        launch(["-LPSubscription", "inactive"])
        XCTAssertTrue(app.buttons["Subscribe"].waitForExistence(timeout: 10))
        reveal(app.buttons["nearby.invite.demo-iphone"]).click()
        // Apple's subscription store view: its contents depend on StoreKit (this scheme has no
        // local StoreKit file, so it shows "Subscription Unavailable"); the sheet itself is the check.
        XCTAssertTrue(app.groups["Subscription Store View Container"].waitForExistence(timeout: 10),
                      "the paywall opens instead of the invitation")
        XCTAssertFalse(app.staticTexts["invite.number"].exists)
    }
}
