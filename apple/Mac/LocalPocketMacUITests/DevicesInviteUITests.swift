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
        XCTAssertTrue(e.waitForExistence(timeout: 10), "\(e) exists")
        // The one the button is in: the first scroll view of the window can be the sidebar.
        let scroll = app.scrollViews.containing(.button, identifier: e.identifier).firstMatch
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
        // Case: Invite (the simulated phone would accept 6 s later), then Cancel invitation while waiting.
        // Expected: the sheet closes and no answer appears, including past the moment it would have arrived;
        // the invitation was really withdrawn: the phone did not join, so it is still offered nearby.
        launch(["-LPInviteOutcome", "joined", "-LPAnswerDelayMs", "6000"])
        reveal(app.buttons["nearby.invite.demo-iphone"]).click()
        let cancel = app.buttons["inviting.cancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 5))
        cancel.click()
        XCTAssertFalse(app.staticTexts["inviting.result"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.buttons["nearby.invite.demo-iphone"].exists)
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
        // Expected: the prompt closes; the start screen (with Ask to join) stays.
        launch(["-LPMockNoGroup", "YES", "-LPIncomingInvite", "team"])
        XCTAssertTrue(app.buttons["invite.decline"].waitForExistence(timeout: 10))
        app.buttons["invite.decline"].click()
        XCTAssertFalse(app.staticTexts["invite.title"].waitForExistence(timeout: 2))
        XCTAssertTrue(app.buttons["welcome.askToJoin"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["devices.leave"].exists)
    }

    // MARK: Leaving

    func testStopSyncingShowsStartScreen() {
        // Case: Stop syncing… then confirm.
        // Expected: the start screen with Ask to join and no Stop syncing button.
        launch([])
        let leave = app.buttons["devices.leave"]
        XCTAssertTrue(leave.waitForExistence(timeout: 10))
        leave.click()
        // The confirmation is a sheet; its button also appears in the Touch Bar, which cannot be
        // clicked, so look inside the sheet only.
        let confirm = app.sheets.buttons["Stop syncing"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.click()
        XCTAssertTrue(app.buttons["welcome.askToJoin"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["devices.leave"].exists)
    }

    // MARK: Ask to join

    private func askResult() -> String {
        let r = app.staticTexts["asking.result"]
        XCTAssertTrue(r.waitForExistence(timeout: 10), "request answered")
        return (r.value as? String).flatMap { $0.isEmpty ? nil : $0 } ?? r.label
    }

    func testWelcomeAskToJoinAccepted() {
        // Case: a Mac without a group: Ask to join on the start page, type "Lin", Ask to join next to "MacBook Air"; accepted.
        // Expected: no "Type a code" choice; the waiting sheet shows the number; then "You joined the shared group on
        // MacBook Air"; after Done the group screen shows (Stop syncing…).
        launch(["-LPMockNoGroup", "YES", "-LPJoinOutcome", "joined"])
        XCTAssertTrue(app.buttons["welcome.askToJoin"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["welcome.code"].exists)
        app.buttons["welcome.askToJoin"].click()
        let name = app.textFields["askJoin.name"]
        XCTAssertTrue(name.waitForExistence(timeout: 5))
        name.click()
        name.typeText("Lin")
        let ask = app.buttons["askJoin.ask.demo-mac"]
        XCTAssertTrue(ask.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["askJoin.ask.demo-iphone"].exists, "a device in no group takes no requests")
        ask.click()
        XCTAssertTrue(app.staticTexts["invite.number"].waitForExistence(timeout: 5))
        XCTAssertEqual(askResult(), "You joined the shared group on MacBook Air")
        app.buttons["asking.done"].click()
        XCTAssertTrue(app.buttons["devices.leave"].waitForExistence(timeout: 10))
    }

    func testAskToJoinDeclinedAndBusy() {
        // Case: Ask to join from Devices next to "MacBook Air"; the simulated member declines (then, relaunched, is busy).
        // Expected: "MacBook Air said no this time"; then "MacBook Air is answering someone else. Try again in a moment."
        launch(["-LPJoinOutcome", "declined"])
        reveal(app.buttons["nearby.askToJoin.demo-mac"]).click()
        XCTAssertEqual(askResult(), "MacBook Air said no this time")
        app.terminate()
        launch(["-LPJoinOutcome", "busy"])
        reveal(app.buttons["nearby.askToJoin.demo-mac"]).click()
        XCTAssertEqual(askResult(), "MacBook Air is answering someone else. Try again in a moment.")
    }

    func testCancelAskToJoinBeforeAnswer() {
        // Case: Ask to join (the simulated member would accept 6 s later), then Cancel request while waiting.
        // Expected: the sheet closes, no answer appears (including past the moment it would have arrived)
        // and this Mac did not join: Ask to join is still offered.
        launch(["-LPJoinOutcome", "joined", "-LPAnswerDelayMs", "6000"])
        reveal(app.buttons["nearby.askToJoin.demo-mac"]).click()
        let cancel = app.buttons["asking.cancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 5))
        cancel.click()
        XCTAssertFalse(app.staticTexts["asking.result"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.buttons["nearby.askToJoin.demo-mac"].exists)
    }

    func testIncomingJoinRequestAcceptedAndDeclined() {
        // Case: "Anna wants to join your shared group" arrives (-LPIncomingJoin); Accept. Relaunched: Decline.
        // Expected: the prompt shows the title and number; Accept closes it with "Anna joined your shared group";
        // Decline closes it without that toast.
        launch(["-LPIncomingJoin", "YES"])
        XCTAssertTrue(app.staticTexts["joinRequest.title"].waitForExistence(timeout: 10))
        XCTAssertTrue(text("Anna wants to join your shared group").exists)
        XCTAssertTrue(app.staticTexts["invite.number"].exists)
        app.buttons["joinRequest.accept"].click()
        XCTAssertTrue(text("Anna joined your shared group").waitForExistence(timeout: 5))
        app.terminate()
        launch(["-LPIncomingJoin", "YES"])
        XCTAssertTrue(app.buttons["joinRequest.decline"].waitForExistence(timeout: 10))
        app.buttons["joinRequest.decline"].click()
        XCTAssertFalse(app.staticTexts["joinRequest.title"].waitForExistence(timeout: 2))
        XCTAssertFalse(text("Anna joined your shared group").exists)
    }

    func testCreateGroupAsksNoPassword() {
        // Case: a Mac without a group: This is my first device › Create group › Skip.
        // Expected: no password field; Create group works right away and shows the Get FaveShare step (QR code and
        // address); Skip → the group screen.
        launch(["-LPMockNoGroup", "YES"])
        XCTAssertTrue(app.buttons["welcome.firstDevice"].waitForExistence(timeout: 10))
        app.buttons["welcome.firstDevice"].click()
        XCTAssertTrue(app.buttons["create.submit"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.secureTextFields.count, 0)
        app.buttons["create.submit"].click()
        let close = app.buttons["getApp.close"]
        XCTAssertTrue(close.waitForExistence(timeout: 10))
        XCTAssertTrue(app.descendants(matching: .any)["getApp.qr"].exists)
        XCTAssertTrue(app.staticTexts["getApp.address"].exists)
        XCTAssertFalse(app.buttons["devices.leave"].exists)
        reveal(close).click()
        XCTAssertTrue(app.buttons["devices.leave"].waitForExistence(timeout: 10))
        XCTAssertFalse(close.exists)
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

    // MARK: Teammates

    func testTeammateRowsOfferOnlyRemovePerson() {
        // Case: the demo group has Anna (two devices) in the shared group (-LPMockTeam).
        // Expected: "Remove Anna…" shows above her devices; neither of her devices has its own Remove button;
        // confirming removes both devices.
        launch(["-LPMockTeam", "YES"])
        let removeAnna = app.buttons["devices.removePerson.p-anna"]
        XCTAssertTrue(removeAnna.waitForExistence(timeout: 10))
        XCTAssertEqual(removeAnna.label, "Remove Anna…")
        XCTAssertFalse(app.buttons["devices.removeDevice.demo-anna-iphone"].exists)
        XCTAssertFalse(app.buttons["devices.removeDevice.demo-anna-mac"].exists)
        reveal(removeAnna).click()
        let confirm = app.sheets.buttons["Remove"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.click()
        XCTAssertFalse(removeAnna.waitForExistence(timeout: 3))
    }
}
