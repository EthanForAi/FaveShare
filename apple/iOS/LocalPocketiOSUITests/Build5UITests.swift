import XCTest

/// Build 5 flows on the simulator with the in-memory core (`-LPMock YES`): nearby invites (receiving
/// and sending, "Add my device", invite to a shared group), onboarding paths and back navigation,
/// the removed start screen, leaving, the subscription gate per forced state, and `-LPScreen`.
final class Build5UITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch(_ extra: [String], simulateMac: Bool = false) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-LPMock", "YES", "-LPNoClipboardCheck", "YES", "-LPSimulateMac", simulateMac ? "YES" : "NO",
                               "-AppleLanguages", "(en)", "-AppleLocale", "en_US"] + extra
        app.launch()
        return app
    }

    private func text(_ app: XCUIApplication, containing s: String) -> XCUIElement {
        app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", s)).firstMatch
    }

    /// The Invite/Add button of a Nearby row (the combined row carries the same identifier).
    private func nearbyButton(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == %@ AND (label == 'Invite' OR label == 'Add')", id)).firstMatch
    }

    /// Welcome › Scan a code › Type the code instead: the local network step (1.1: "Find my devices" left the
    /// welcome screen; typing a code is reached from the scan screen).
    private func openTypeTheCode(_ app: XCUIApplication) {
        XCTAssertTrue(app.buttons["onboarding.scan"].waitForExistence(timeout: 10))
        app.buttons["onboarding.scan"].tap()
        let typeCode = app.buttons["scan.typeCode"]
        XCTAssertTrue(typeCode.waitForExistence(timeout: 5))
        typeCode.tap()
    }

    /// Scrolls the current screen up until `e` can be tapped.
    private func reveal(_ e: XCUIElement, in app: XCUIApplication, tries: Int = 8) {
        var n = 0
        while !(e.exists && e.isHittable) && n < tries { app.swipeUp(); n += 1 }
    }

    // MARK: Receiving an invitation

    func testSharedGroupInvitePromptAndAccept() {
        // Case: -LPScreen invite (Wen's Mac invites this iPhone to a shared group), no other device linked.
        // Expected: the title, "Team: Wen and Anna", number 47, a name field, no leave warning; Accept with "Anna" →
        // toast "You joined Wen's shared group" and the Devices tab.
        let app = launch(["-LPScreen", "invite"])
        let title = app.staticTexts["invite.title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertEqual(title.label, "Wen's Mac invites you to join their shared group")
        XCTAssertTrue(app.staticTexts["Team: Wen and Anna"].exists)
        XCTAssertEqual(app.staticTexts["invite.number"].label, "Number 47")
        XCTAssertFalse(app.otherElements["invite.leaveWarning"].exists || app.staticTexts["invite.leaveWarning"].exists)
        let name = app.textFields["invite.name"]
        XCTAssertTrue(name.exists)
        name.tap()
        name.typeText("Anna")
        app.buttons["invite.accept"].tap()
        XCTAssertTrue(app.staticTexts["You joined Wen's shared group"].waitForExistence(timeout: 5))
        XCTAssertFalse(title.exists)
        XCTAssertTrue(app.tabBars.buttons["Devices"].isSelected)
    }

    func testMyDeviceInvitePromptHasNoNameFieldAndLinks() {
        // Case: -LPScreen invite-mine ("Add my device" from Wen's Mac).
        // Expected: "Wen's Mac wants to add this iPhone as one of its own devices", the Only me note, no name field;
        // Accept → toast "This iPhone is now linked with Wen's Mac".
        let app = launch(["-LPScreen", "invite-mine"])
        let title = app.staticTexts["invite.title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertEqual(title.label, "Wen's Mac wants to add this iPhone as one of its own devices")
        XCTAssertTrue(text(app, containing: "including Only me").exists)
        XCTAssertFalse(app.textFields["invite.name"].exists)
        app.buttons["invite.accept"].tap()
        XCTAssertTrue(app.staticTexts["This iPhone is now linked with Wen's Mac"].waitForExistence(timeout: 5))
    }

    func testInvitePromptWarnsWhenInAnotherGroup() {
        // Case: linked with the simulated MacBook (My devices): an invitation to a shared group arrives; then, in a
        // new launch, an "Add my device" invitation from Wen's Mac.
        // Expected (1.1: My devices stay linked when joining a shared group): no leave warning for the shared-group
        // invitation; for "Add my device" the warning "This iPhone leaves its current group first and stops syncing
        // with MacBook. …" (it becomes Wen's Mac's device and leaves its own).
        let shared = launch(["-LPScreen", "invite"], simulateMac: true)
        XCTAssertTrue(shared.staticTexts["invite.title"].waitForExistence(timeout: 10))
        XCTAssertFalse(text(shared, containing: "leaves its current group").waitForExistence(timeout: 3))
        XCTAssertFalse(shared.staticTexts["invite.leaveWarning"].exists)
        shared.terminate()
        let mine = launch(["-LPScreen", "invite-mine"], simulateMac: true)
        XCTAssertTrue(mine.staticTexts["invite.title"].waitForExistence(timeout: 10))
        XCTAssertTrue(text(mine, containing: "leaves its current group first and stops syncing with MacBook").waitForExistence(timeout: 3))
    }

    func testDeclineClosesThePrompt() {
        // Case: an invitation, Decline.
        // Expected: the prompt closes; no "joined" toast; the app stays on its tabs.
        let app = launch(["-LPScreen", "invite"])
        XCTAssertTrue(app.staticTexts["invite.title"].waitForExistence(timeout: 10))
        app.buttons["invite.decline"].tap()
        XCTAssertTrue(app.staticTexts["invite.title"].waitForNonExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["You joined Wen's shared group"].exists)
        XCTAssertTrue(app.tabBars.buttons["Favorites"].exists)
    }

    func testAcceptWithoutSubscriptionOpensPaywallAndKeepsPrompt() {
        // Case: -LPSubscription inactive, an invitation, Accept.
        // Expected: the paywall opens ("Save once. Share anywhere."); no "joined" toast.
        let app = launch(["-LPScreen", "invite", "-LPSubscription", "inactive"])
        XCTAssertTrue(app.staticTexts["invite.title"].waitForExistence(timeout: 10))
        app.buttons["invite.accept"].tap()
        XCTAssertTrue(app.staticTexts["Save once. Share anywhere."].waitForExistence(timeout: 10))
        XCTAssertFalse(app.staticTexts["You joined Wen's shared group"].exists)
    }

    // MARK: Sending an invitation

    func testInviteNearbyDeviceToSharedGroup() {
        // Case: Devices tab, Invite next to "iPhone 17" (code 4821); the mock answers "joined" after 2 s.
        // Expected: the inviting sheet with number 47 and "Waiting for iPhone 17…", then "Anna's iPhone 17 joined your
        // shared group"; Done closes it and the device is no longer listed.
        let app = launch(["-LPScreen", "devices"])
        let invite = nearbyButton(app, "nearby.invite.demo-iphone")
        reveal(invite, in: app)
        XCTAssertTrue(invite.waitForExistence(timeout: 10))
        invite.tap()
        XCTAssertTrue(app.staticTexts["Waiting for iPhone 17…"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.staticTexts["invite.number"].label, "Number 47")
        let result = app.staticTexts["inviting.result"]
        XCTAssertTrue(result.waitForExistence(timeout: 8))
        XCTAssertEqual(result.label, "Anna's iPhone 17 joined your shared group")
        app.buttons["inviting.done"].tap()
        XCTAssertTrue(result.waitForNonExistence(timeout: 5))
        XCTAssertFalse(nearbyButton(app, "nearby.invite.demo-iphone").exists)
    }

    func testAddMyDeviceFromDevices() {
        // Case: Devices › Add my device › Add next to "iPhone 17".
        // Expected: the number shows, then "My iPhone 17 is now one of your devices".
        let app = launch(["-LPScreen", "devices"])
        let addMine = app.buttons["devices.addMine"]
        reveal(addMine, in: app)
        XCTAssertTrue(addMine.waitForExistence(timeout: 10))
        addMine.tap()
        let add = nearbyButton(app, "nearby.add.demo-iphone")
        XCTAssertTrue(add.waitForExistence(timeout: 5))
        add.tap()
        let result = app.staticTexts["inviting.result"]
        XCTAssertTrue(result.waitForExistence(timeout: 10), "the inviting sheet shows over the Add my device sheet")
        XCTAssertEqual(result.label, "My iPhone 17 is now one of your devices")
    }

    func testCancelInvitationWithdrawsIt() {
        // Case: Invite "iPhone 17", then Cancel invitation at once; wait past the mock's 2 s answer.
        // Expected: the sheet closes and the device is still listed (the invitation was withdrawn, nobody joined).
        let app = launch(["-LPScreen", "devices"])
        let invite = nearbyButton(app, "nearby.invite.demo-iphone")
        reveal(invite, in: app)
        XCTAssertTrue(invite.waitForExistence(timeout: 10))
        invite.tap()
        let cancel = app.buttons["inviting.cancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 5))
        cancel.tap()
        XCTAssertTrue(cancel.waitForNonExistence(timeout: 5))
        let stillThere = nearbyButton(app, "nearby.invite.demo-iphone")
        // The mock answers 2 s after the invitation; check after that.
        XCTAssertFalse(app.staticTexts["inviting.result"].waitForExistence(timeout: 3.5))
        XCTAssertTrue(stillThere.exists, "a withdrawn invitation must not add the device")
    }

    func testDevicesWithoutSubscriptionHidesNearbyAndOffersSubscribe() {
        // Case: -LPSubscription inactive, Devices tab.
        // Expected: the "Sync is paused" banner with Subscribe; no Invite buttons; Add my device opens the paywall.
        let app = launch(["-LPScreen", "devices", "-LPSubscription", "inactive"])
        XCTAssertTrue(text(app, containing: "Sync is paused").waitForExistence(timeout: 10))
        XCTAssertFalse(nearbyButton(app, "nearby.invite.demo-iphone").exists)
        let addMine = app.buttons["devices.addMine"]
        reveal(addMine, in: app)
        addMine.tap()
        XCTAssertTrue(app.staticTexts["Save once. Share anywhere."].waitForExistence(timeout: 10))
    }

    // MARK: Onboarding paths

    func testOnboardingAddMyDeviceNearbyAccept() {
        // Case: welcome screen (-LPOnboarding), Add my device → nearby list → Add "iPhone 17" → it joins.
        // Expected: the onboarding closes by itself (the tabs show), the result sheet says "My iPhone 17 is now one of
        // your devices"; Done leaves the app on Favorites.
        let app = launch(["-LPOnboarding", "YES"])
        let addMine = app.buttons["onboarding.addMine"]
        XCTAssertTrue(addMine.waitForExistence(timeout: 10))
        addMine.tap()
        let add = nearbyButton(app, "nearby.add.demo-iphone")
        XCTAssertTrue(add.waitForExistence(timeout: 5))
        add.tap()
        let result = app.staticTexts["inviting.result"]
        XCTAssertTrue(result.waitForExistence(timeout: 10))
        XCTAssertEqual(result.label, "My iPhone 17 is now one of your devices")
        app.buttons["inviting.done"].tap()
        XCTAssertTrue(app.buttons["fab.add"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["onboarding.scan"].exists)
    }

    func testOnboardingBackNavigation() {
        // Case: welcome → Scan a code → Type the code instead → Continue → found device → join screen, then Back
        // four times (1.1: "Find my devices" left the welcome screen; typing a code is reached from the scan screen).
        // Expected: each Back returns to the step before: join screen → finding → local network → scan → welcome.
        let app = launch(["-LPOnboarding", "YES"], simulateMac: true)
        openTypeTheCode(app)
        XCTAssertTrue(app.buttons["onboarding.continue"].waitForExistence(timeout: 5))
        app.buttons["onboarding.continue"].tap()
        let found = app.buttons["onboarding.found"].firstMatch
        XCTAssertTrue(found.waitForExistence(timeout: 8))
        found.tap()
        XCTAssertTrue(app.buttons["onboarding.join"].waitForExistence(timeout: 5))
        let back = app.navigationBars.buttons.element(boundBy: 0)
        back.tap()
        XCTAssertTrue(app.buttons["onboarding.found"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["onboarding.join"].exists)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["onboarding.continue"].waitForExistence(timeout: 5))
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["scan.typeCode"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["onboarding.continue"].exists)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["onboarding.scan"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["scan.typeCode"].exists)
    }

    func testOnboardingWrongCodeThenWrongPasswordThenRightPassword() {
        // Case: join the simulated Mac with a wrong code, then a wrong password, then the right password.
        // Expected: "That code didn't match…"; "That password didn't work. 4 tries left before a short wait."; then
        // "You are in" and the app.
        let app = launch(["-LPOnboarding", "YES"], simulateMac: true)
        openTypeTheCode(app)
        app.buttons["onboarding.continue"].tap()
        let found = app.buttons["onboarding.found"].firstMatch
        XCTAssertTrue(found.waitForExistence(timeout: 8))
        found.tap()
        let code = app.textFields["onboarding.deviceCode"]
        XCTAssertTrue(code.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["onboarding.join"].isEnabled, "fewer than 8 code characters")
        code.tap()
        code.typeText("AAAA-BBBB")
        app.buttons["onboarding.join"].tap()
        XCTAssertTrue(text(app, containing: "That code didn't match").waitForExistence(timeout: 5))
        app.buttons["Group password"].tap()
        let field = app.textFields["password.field"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText("wrong-password")
        app.buttons["onboarding.join"].tap()
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "4 tries left")).firstMatch.waitForExistence(timeout: 5))
        field.tap()
        field.press(forDuration: 1.0)
        if app.menuItems["Select All"].waitForExistence(timeout: 2) { app.menuItems["Select All"].tap() }
        field.typeText(XCUIKeyboardKey.delete.rawValue)
        field.typeText("harbor-maple-71")
        app.buttons["onboarding.join"].tap()
        XCTAssertTrue(app.buttons["onboarding.open"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.staticTexts["You are in"].exists)
        app.buttons["onboarding.open"].tap()
        XCTAssertTrue(app.buttons["fab.add"].waitForExistence(timeout: 5))
    }

    func testManualAddressValidation() {
        // Case: (Scan a code › Type the code instead ›) Finding your devices › "Not showing? Enter the Mac's address",
        // "my mac" → Continue; then "127.0.0.1:47700".
        // Expected: "Check the address and port." for the first; the second opens the join screen for "Mac".
        let app = launch(["-LPOnboarding", "YES"])
        openTypeTheCode(app)
        app.buttons["onboarding.continue"].tap()
        let manual = app.buttons["Not showing? Enter the Mac's address"]
        XCTAssertTrue(manual.waitForExistence(timeout: 5))
        manual.tap()
        let address = app.textFields["Address"]
        XCTAssertTrue(address.waitForExistence(timeout: 5))
        address.tap()
        address.typeText("my mac")
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.staticTexts["Check the address and port."].waitForExistence(timeout: 3))
        address.tap()
        address.press(forDuration: 1.0)
        if app.menuItems["Select All"].waitForExistence(timeout: 2) { app.menuItems["Select All"].tap() }
        address.typeText(XCUIKeyboardKey.delete.rawValue)
        address.typeText("127.0.0.1:47700")
        app.buttons["Continue"].tap()
        XCTAssertTrue(app.buttons["onboarding.join"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Mac"].exists)
    }

    func testOnboardingButtonsWithoutSubscriptionOpenPaywall() {
        // Case: -LPSubscription inactive on the welcome screen: Scan a code (1.1: the way to join another device;
        // "Find my devices" left the welcome screen).
        // Expected: the paywall instead of the next step (no scan screen).
        let app = launch(["-LPOnboarding", "YES", "-LPSubscription", "inactive"])
        XCTAssertTrue(app.buttons["onboarding.scan"].waitForExistence(timeout: 10))
        app.buttons["onboarding.scan"].tap()
        XCTAssertTrue(app.staticTexts["Save once. Share anywhere."].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["scan.typeCode"].exists)
    }

    // MARK: Removed and leaving

    func testRemovedStartScreen() {
        // Case: -LPScreen removed.
        // Expected: the welcome screen with the note "This iPhone was removed from its group…" and every way to start:
        // Scan a code, Add my device, Invite to shared group, This is my first device (1.1: no Find my devices).
        let app = launch(["-LPScreen", "removed"])
        XCTAssertTrue(text(app, containing: "This iPhone was removed from its group").waitForExistence(timeout: 10))
        for id in ["onboarding.scan", "onboarding.addMine", "onboarding.nearby", "onboarding.firstDevice"] {
            XCTAssertTrue(app.buttons[id].exists, id)
        }
        XCTAssertFalse(app.buttons["onboarding.findMac"].exists)
    }

    func testMacRemovesThisIPhoneShowsRemovedScreen() {
        // Case: Settings › Developer › "Mac removes this iPhone" (simulated Mac).
        // Expected: the removed start screen appears.
        let app = launch(["-LPScreen", "settings"], simulateMac: true)
        let remove = app.buttons["Mac removes this iPhone"]
        reveal(remove, in: app, tries: 14)
        XCTAssertTrue(remove.waitForExistence(timeout: 5))
        remove.tap()
        XCTAssertTrue(text(app, containing: "This iPhone was removed from its group").waitForExistence(timeout: 8))
    }

    func testLeaveShowsWelcomeNotRemoved() {
        // Case: Devices › Stop syncing this iPhone › Stop syncing.
        // Expected: the welcome screen without the removed note; the toast "This iPhone stopped syncing. Its favorites stay here."
        let app = launch(["-LPScreen", "devices"], simulateMac: true)
        let leave = app.buttons["devices.leave"]
        reveal(leave, in: app)
        XCTAssertTrue(leave.waitForExistence(timeout: 10))
        leave.tap()
        let confirm = app.buttons["Stop syncing"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        XCTAssertTrue(app.buttons["onboarding.firstDevice"].waitForExistence(timeout: 8))
        XCTAssertFalse(text(app, containing: "was removed from its group").exists)
        XCTAssertTrue(app.staticTexts["This iPhone stopped syncing. Its favorites stay here."].waitForExistence(timeout: 3))
    }

    // MARK: Subscription per forced state

    func testAddPerForcedState() {
        // Case: + on Favorites with -LPSubscription inactive, trial, active.
        // Expected: inactive → paywall, no add sheet; trial and active → the add sheet (Write a note).
        for (state, paywall) in [("inactive", true), ("trial", false), ("active", false)] {
            let app = launch(["-LPSubscription", state])
            let fab = app.buttons["fab.add"]
            XCTAssertTrue(fab.waitForExistence(timeout: 10), state)
            fab.tap()
            if paywall {
                XCTAssertTrue(app.staticTexts["Save once. Share anywhere."].waitForExistence(timeout: 10), state)
                XCTAssertFalse(app.buttons["add.note"].exists, state)
            } else {
                XCTAssertTrue(app.buttons["add.note"].waitForExistence(timeout: 5), state)
            }
            app.terminate()
        }
    }

    func testSettingsSubscriptionStatusPerForcedState() {
        // Case: Settings with -LPSubscription inactive / trial / active; and no forced state (demo data: unlocked).
        // Expected: "Not subscribed" + Start Free Month; "Free month" + Manage Subscription; "Subscribed" + Manage Subscription; no
        // Subscription section at all when unlocked.
        let rows: [(String?, String?, String?)] = [
            ("inactive", "Not subscribed", "Start Free Month"),
            ("trial", "Free month", "Manage Subscription"),
            ("active", "Subscribed", "Manage Subscription"),
            (nil, nil, nil),
        ]
        for (state, status, button) in rows {
            let app = launch(["-LPScreen", "settings"] + (state.map { ["-LPSubscription", $0] } ?? []))
            XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10), state ?? "nil")
            sleep(1)
            if let status, let button {
                reveal(app.buttons["Restore Purchases"], in: app)
                XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", status)).firstMatch.exists, state ?? "nil")
                XCTAssertTrue(app.buttons[button].exists, state ?? "nil")
                XCTAssertTrue(app.buttons["Restore Purchases"].exists, state ?? "nil")
            } else {
                reveal(app.switches["settings.clipboard"], in: app)
                XCTAssertTrue(app.switches["settings.clipboard"].exists)
                XCTAssertFalse(app.buttons["Restore Purchases"].exists, "unlocked demo data has no subscription section")
            }
            app.terminate()
        }
    }

    func testDevicesSubscribeButtonOpensPaywall() {
        // Case: -LPSubscription inactive, Devices › "Sync is paused" banner › Subscribe.
        // Expected: the paywall.
        let app = launch(["-LPScreen", "devices", "-LPSubscription", "inactive"])
        let subscribe = app.buttons["Subscribe"]
        XCTAssertTrue(subscribe.waitForExistence(timeout: 10))
        subscribe.tap()
        XCTAssertTrue(app.staticTexts["Save once. Share anywhere."].waitForExistence(timeout: 10))
    }

    // MARK: -LPScreen

    func testLaunchScreens() {
        // Case: -LPScreen history, settings, add, paywall, detail:<Company intro id>.
        // Expected: History's "Only on this iPhone" note; the Settings clipboard toggle; the add sheet; the paywall;
        // the detail screen with Share.
        let intro = "f" + String(repeating: "0", count: 30) + "1"
        let rows: [(String, (XCUIApplication) -> XCUIElement)] = [
            ("history", { $0.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Only on this iPhone")).firstMatch }),
            ("settings", { $0.staticTexts["Language"].firstMatch }),
            ("add", { $0.buttons["add.note"] }),
            ("paywall", { $0.staticTexts["Save once. Share anywhere."] }),
            ("detail:\(intro)", { $0.buttons["detail.share"] }),
        ]
        for (screen, element) in rows {
            let app = launch(["-LPScreen", screen])
            XCTAssertTrue(element(app).waitForExistence(timeout: 10), screen)
            app.terminate()
        }
    }
}
