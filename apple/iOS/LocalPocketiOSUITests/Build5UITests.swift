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
        // invitation; for "Add my device" the note "Your other devices come along: MacBook. …" (it becomes Wen's
        // Mac's device and its own devices come along).
        let shared = launch(["-LPScreen", "invite"], simulateMac: true)
        XCTAssertTrue(shared.staticTexts["invite.title"].waitForExistence(timeout: 10))
        XCTAssertFalse(text(shared, containing: "come along").waitForExistence(timeout: 3))
        XCTAssertFalse(shared.staticTexts["invite.leaveWarning"].exists)
        shared.terminate()
        let mine = launch(["-LPScreen", "invite-mine"], simulateMac: true)
        XCTAssertTrue(mine.staticTexts["invite.title"].waitForExistence(timeout: 10))
        XCTAssertTrue(text(mine, containing: "Your other devices come along: MacBook").waitForExistence(timeout: 3))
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
        // Expected: the paywall opens (its sheet, not its headline: on a new simulator StoreKit can take over 10 s to load the product, and the headline waits for it); no "joined" toast.
        let app = launch(["-LPScreen", "invite", "-LPSubscription", "inactive"])
        XCTAssertTrue(app.staticTexts["invite.title"].waitForExistence(timeout: 10))
        app.buttons["invite.accept"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["paywall"].waitForExistence(timeout: 10))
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
        XCTAssertTrue(app.descendants(matching: .any)["paywall"].waitForExistence(timeout: 10))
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
        XCTAssertFalse(app.buttons["onboarding.askToJoin"].exists)
    }

    func testOnboardingBackNavigation() {
        // Case: welcome → Ask to join, Back; → This is my first device, Back.
        // Expected: each step shows its own screen and Back returns to the welcome screen.
        let app = launch(["-LPOnboarding", "YES"])
        XCTAssertTrue(app.buttons["onboarding.askToJoin"].waitForExistence(timeout: 10))
        app.buttons["onboarding.askToJoin"].tap()
        XCTAssertTrue(app.textFields["askJoin.name"].waitForExistence(timeout: 5))
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["onboarding.askToJoin"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.textFields["askJoin.name"].exists)
        app.buttons["onboarding.firstDevice"].tap()
        XCTAssertTrue(app.buttons["onboarding.create"].waitForExistence(timeout: 5))
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["onboarding.firstDevice"].waitForExistence(timeout: 5))
    }

    func testCreateGroupAsksNoPassword() {
        // Case: welcome → This is my first device → Create group (name left empty).
        // Expected: no password field and no strength meter; "Your group is ready" and the Get FaveShare step with the
        // address faveshare.wiseengage.ai/get, no way back; Send link opens the share sheet and turns Skip into Done; Done → the app.
        let app = launch(["-LPOnboarding", "YES"])
        XCTAssertTrue(app.buttons["onboarding.firstDevice"].waitForExistence(timeout: 10))
        app.buttons["onboarding.firstDevice"].tap()
        XCTAssertTrue(app.buttons["onboarding.create"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.textFields["password.field"].exists)
        XCTAssertFalse(app.secureTextFields.firstMatch.exists)
        app.buttons["onboarding.create"].tap()
        XCTAssertTrue(app.staticTexts["Your group is ready"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.staticTexts["Get FaveShare on your other device"].exists)
        XCTAssertEqual(app.staticTexts["getApp.address"].label, "faveshare.wiseengage.ai/get")
        XCTAssertFalse(app.navigationBars.buttons.element(boundBy: 0).exists)
        XCTAssertEqual(app.buttons["onboarding.open"].label, "Skip")
        app.buttons["getApp.send"].tap()
        let sheet = app.otherElements["ActivityListView"]
        XCTAssertTrue(sheet.waitForExistence(timeout: 10))
        let close = app.buttons["header.closeButton"]
        if close.waitForExistence(timeout: 3) { close.tap() } else { app.swipeDown(velocity: .fast) }
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5))
        XCTAssertEqual(app.buttons["onboarding.open"].label, "Done")
        app.buttons["onboarding.open"].tap()
        XCTAssertTrue(app.buttons["fab.add"].waitForExistence(timeout: 5))
    }

    func testAddMyDeviceHelpsWhenNothingIsNearby() {
        // Case: welcome → Add my device with no device nearby; tap "Don't have FaveShare there yet? Get it". Then the
        // same with devices nearby, and Invite to shared group with none.
        // Expected: the help opens in place with the address and Send link; with devices nearby there is no help, only
        // their Add buttons; the shared-group list has no help.
        let app = launch(["-LPOnboarding", "YES", "-LPMockNoNearby", "YES"])
        XCTAssertTrue(app.buttons["onboarding.addMine"].waitForExistence(timeout: 10))
        app.buttons["onboarding.addMine"].tap()
        let help = app.buttons["getApp.help"]
        XCTAssertTrue(help.waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["getApp.address"].exists)
        help.tap()
        XCTAssertTrue(app.staticTexts["getApp.address"].waitForExistence(timeout: 5))
        XCTAssertEqual(app.staticTexts["getApp.address"].label, "faveshare.wiseengage.ai/get")
        XCTAssertTrue(app.buttons["getApp.send"].isHittable)
        XCTAssertFalse(help.exists)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["onboarding.nearby"].waitForExistence(timeout: 5))
        app.buttons["onboarding.nearby"].tap()
        XCTAssertTrue(app.staticTexts["nearby.empty"].waitForExistence(timeout: 5))
        XCTAssertFalse(help.exists)

        let busy = launch(["-LPOnboarding", "YES"])
        XCTAssertTrue(busy.buttons["onboarding.addMine"].waitForExistence(timeout: 10))
        busy.buttons["onboarding.addMine"].tap()
        XCTAssertTrue(nearbyButton(busy, "nearby.add.demo-iphone").waitForExistence(timeout: 5))
        XCTAssertFalse(busy.buttons["getApp.help"].exists)
    }

    func testManualAddressValidation() {
        // Case: Devices › "Not connecting? Enter the device's address" (for a member Bonjour can't find): "my mac" →
        // Continue; then "127.0.0.1:47700".
        // Expected: "Check the address and port." for the first; the second closes the sheet with the toast
        // "Connecting to 127.0.0.1:47700…".
        let app = launch(["-LPScreen", "devices"])
        let manual = app.buttons["devices.address"]
        reveal(manual, in: app, tries: 14)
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
        XCTAssertTrue(text(app, containing: "Connecting to 127.0.0.1:47700").waitForExistence(timeout: 5))
    }

    func testOnboardingButtonsWithoutSubscriptionOpenPaywall() {
        // Case: -LPSubscription inactive on the welcome screen: Ask to join.
        // Expected: the paywall instead of the next step (no Ask to join screen).
        let app = launch(["-LPOnboarding", "YES", "-LPSubscription", "inactive"])
        XCTAssertTrue(app.buttons["onboarding.askToJoin"].waitForExistence(timeout: 10))
        app.buttons["onboarding.askToJoin"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["paywall"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.textFields["askJoin.name"].exists)
    }

    // MARK: Removed and leaving

    func testRemovedStartScreen() {
        // Case: -LPScreen removed.
        // Expected: the welcome screen with the note "This iPhone was removed from its group…" and every way to start:
        // Add my device, Invite to shared group, Ask to join, This is my first device (no Scan a code).
        let app = launch(["-LPScreen", "removed"])
        XCTAssertTrue(text(app, containing: "This iPhone was removed from its group").waitForExistence(timeout: 10))
        for id in ["onboarding.addMine", "onboarding.nearby", "onboarding.askToJoin", "onboarding.firstDevice"] {
            XCTAssertTrue(app.buttons[id].exists, id)
        }
        XCTAssertFalse(app.buttons["onboarding.scan"].exists)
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
        let app = launch(["-LPScreen", "devices", "-LPToastSeconds", "20"], simulateMac: true)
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
                XCTAssertTrue(app.descendants(matching: .any)["paywall"].waitForExistence(timeout: 10), state)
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

    func testKeepHistoryForPickerInSettings() {
        // Case: Settings › History on a fresh demo iPhone; open "Keep History for" and pick "7 days"; open it again.
        // Expected: the row shows "1 day" at first; the menu offers 1 day, 7 days, 30 days, 90 days and Forever;
        // after the pick the row shows "7 days" (the choice is saved and read back).
        let app = launch(["-LPScreen", "settings"])
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
        let row = app.buttons["settings.retention"]
        reveal(row, in: app)
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        XCTAssertTrue(row.label.contains("Keep History for"), row.label)
        XCTAssertTrue(row.label.contains("1 day"), row.label)
        row.tap()
        for choice in ["1 day", "7 days", "30 days", "90 days", "Forever"] {
            XCTAssertTrue(app.buttons[choice].waitForExistence(timeout: 5), choice)
        }
        app.buttons["7 days"].tap()
        let picked = NSPredicate(format: "label CONTAINS '7 days'")
        expectation(for: picked, evaluatedWith: row)
        waitForExpectations(timeout: 5)
    }

    func testDevicesSubscribeButtonOpensPaywall() {
        // Case: -LPSubscription inactive, Devices › "Sync is paused" banner › Subscribe.
        // Expected: the paywall.
        let app = launch(["-LPScreen", "devices", "-LPSubscription", "inactive"])
        let subscribe = app.buttons["Subscribe"]
        XCTAssertTrue(subscribe.waitForExistence(timeout: 10))
        subscribe.tap()
        XCTAssertTrue(app.descendants(matching: .any)["paywall"].waitForExistence(timeout: 10))
    }

    // MARK: -LPScreen

    func testLaunchScreens() {
        // Case: -LPScreen history, settings, add, paywall, detail:<School pickup id>.
        // Expected: History's "Only on this iPhone" note; the Settings clipboard toggle; the add sheet; the paywall;
        // the detail screen with Share.
        let intro = "f" + String(repeating: "0", count: 30) + "1"
        let rows: [(String, (XCUIApplication) -> XCUIElement)] = [
            ("history", { $0.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Only on this iPhone")).firstMatch }),
            ("settings", { $0.staticTexts["Language"].firstMatch }),
            ("add", { $0.buttons["add.note"] }),
            ("paywall", { $0.descendants(matching: .any)["paywall"] }),
            ("detail:\(intro)", { $0.buttons["detail.share"] }),
        ]
        for (screen, element) in rows {
            let app = launch(["-LPScreen", screen])
            XCTAssertTrue(element(app).waitForExistence(timeout: 10), screen)
            app.terminate()
        }
    }

    // MARK: Ask to join

    func testAskToJoinFromDevicesDeclinedBusyAndCancel() {
        // Case: Devices › Ask to join next to the MacBook Air: declined; relaunched busy; relaunched and cancelled.
        // Expected: "MacBook Air said no this time"; "MacBook Air is answering someone else. Try again in a moment.";
        // Cancel request closes the sheet and no answer shows afterwards.
        for (outcome, expected) in [("declined", "MacBook Air said no this time"),
                                    ("busy", "MacBook Air is answering someone else. Try again in a moment.")] {
            let app = launch(["-LPScreen", "devices", "-LPJoinOutcome", outcome])
            let ask = app.buttons["nearby.askToJoin.demo-mac"]
            reveal(ask, in: app, tries: 10)
            XCTAssertTrue(ask.waitForExistence(timeout: 8))
            ask.tap()
            let result = app.staticTexts["asking.result"]
            XCTAssertTrue(result.waitForExistence(timeout: 10))
            XCTAssertEqual(result.label, expected)
            app.terminate()
        }
        let app = launch(["-LPScreen", "devices"])
        let ask = app.buttons["nearby.askToJoin.demo-mac"]
        reveal(ask, in: app, tries: 10)
        ask.tap()
        let cancel = app.buttons["asking.cancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 5))
        cancel.tap()
        XCTAssertFalse(app.staticTexts["asking.result"].waitForExistence(timeout: 4))
    }

    func testIncomingJoinRequestAcceptAndDecline() {
        // Case: -LPScreen join-request ("Anna wants to join your shared group"): Accept; relaunched: Decline.
        // Expected: title and "Number 58"; Accept → toast "Anna joined your shared group"; Decline → the prompt
        // closes without that toast.
        var app = launch(["-LPScreen", "join-request"])
        let title = app.staticTexts["joinRequest.title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertEqual(title.label, "Anna wants to join your shared group")
        XCTAssertEqual(app.staticTexts["invite.number"].label, "Number 58")
        app.buttons["joinRequest.accept"].tap()
        XCTAssertTrue(app.staticTexts["Anna joined your shared group"].waitForExistence(timeout: 5))
        app.terminate()
        app = launch(["-LPScreen", "join-request"])
        XCTAssertTrue(app.buttons["joinRequest.decline"].waitForExistence(timeout: 10))
        app.buttons["joinRequest.decline"].tap()
        XCTAssertFalse(app.staticTexts["joinRequest.title"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.staticTexts["Anna joined your shared group"].exists)
    }

    // MARK: Teammates

    func testTeammateRowsOfferOnlyRemovePerson() {
        // Case: Devices with Anna (two devices) in the shared group (-LPMockTeam).
        // Expected: "Remove Anna…" shows; her devices have no options menu (no per-device Remove); confirming removes her.
        let app = launch(["-LPScreen", "devices", "-LPMockTeam", "YES"])
        let removeAnna = app.buttons["devices.removePerson.p-anna"]
        reveal(removeAnna, in: app, tries: 8)
        XCTAssertTrue(removeAnna.waitForExistence(timeout: 8))
        XCTAssertEqual(removeAnna.label, "Remove Anna…")
        XCTAssertFalse(app.buttons["devices.deviceMenu.demo-anna-iphone"].exists)
        XCTAssertFalse(app.buttons["devices.deviceMenu.demo-anna-mac"].exists)
        removeAnna.tap()
        let confirm = app.buttons.matching(NSPredicate(format: "label == 'Remove'")).firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        XCTAssertFalse(removeAnna.waitForExistence(timeout: 3))
    }
}
