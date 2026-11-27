import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// Nearby invites on the iPhone (Build 5): the Nearby list, sending an invitation ("Invite to
/// shared group" and "Add my device"), its answer, withdrawing it, and the invited side's prompt
/// and answer, plus how they combine with onboarding, removal, leaving and the subscription.
@MainActor
final class AppModelInviteTests: XCTestCase {
    private func phone(hasGroup: Bool = true, seed: Bool = false) -> MockCore {
        let c = MockCore(deviceName: "iPhone", kind: .iphone, seed: seed, hasGroup: hasGroup)
        c.demoInviteDelay = .milliseconds(60)
        return c
    }

    // MARK: Nearby list

    func testReloadNearbyListsDevicesOnWiFi() async {
        // Case: the mock's two nearby devices, network allowed.
        // Expected: `nearby` lists "demo-iphone" (iPhone 17, code 4821) and "demo-mac" (in another group), in that order.
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        await model.didBecomeActive()
        XCTAssertEqual(model.nearby.map(\.id), ["demo-iphone", "demo-mac"])
        XCTAssertEqual(model.nearby.first?.model, "iPhone 17")
        XCTAssertEqual(model.nearby.last?.inOtherGroup, true)
    }

    func testReloadNearbyIsEmptyOffWiFi() async {
        // Case: the monitor reports no Wi-Fi.
        // Expected: the core gets setNetworkAllowed(false) and `nearby` is empty.
        let model = AppTest.model(phone(), wifi: false)
        await model.start()
        await model.didBecomeActive()
        XCTAssertFalse(model.coordinator.networkAllowed)
        XCTAssertEqual(model.nearby, [])
    }

    func testNearbyChangedEventReloadsTheList() async {
        // Case: a device leaves the mock's list, then the core emits nearbyChanged.
        // Expected: `nearby` follows (only "demo-mac" left).
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        core.demoNearby.removeAll { $0.id == "demo-iphone" }
        model.handle(.nearbyChanged)
        await AppTest.eventually("list reloaded") { model.nearby.map(\.id) == ["demo-mac"] }
    }

    func testNearbyRowDetailShowsCodeAndOtherGroup() {
        // Case: rows with a code only, code + in another group, and neither.
        // Expected: "Code 4821", "Code 0937 · In another group", "In another group", "".
        let section = NearbySection()
        let rows: [(NearbyDevice, String)] = [
            (NearbyDevice(id: "a", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false), "Code 4821"),
            (NearbyDevice(id: "b", model: "MacBook Air", kind: .mac, shortCode: "0937", inOtherGroup: true), "Code 0937 · In another group"),
            (NearbyDevice(id: "c", model: "iPad", kind: .ipad, shortCode: nil, inOtherGroup: true), "In another group"),
            (NearbyDevice(id: "d", model: "iPad", kind: .ipad, shortCode: nil, inOtherGroup: false), ""),
        ]
        for (d, expected) in rows { XCTAssertEqual(section.detail(d), expected, d.id) }
    }

    // MARK: Sending

    func testInviteToSharedGroupShowsNumberThenJoined() async throws {
        // Case: Invite "demo-iphone" as a new person; the mock answers "joined" as "Anna's iPhone 17".
        // Expected: outgoing has the number 47 ("47"), model "iPhone 17", mine false, no outcome; after the
        // answer: outcome .joined, answeredName "Anna's iPhone 17", text "Anna's iPhone 17 joined your shared group",
        // and the device is gone from the Nearby list.
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        let d = try XCTUnwrap(model.nearby.first { $0.id == "demo-iphone" })
        await model.invite(d)
        let o = try XCTUnwrap(model.outgoing)
        XCTAssertEqual(o.invite.numberText, "47")
        XCTAssertEqual(o.model, "iPhone 17")
        XCTAssertFalse(o.mine)
        XCTAssertNil(o.outcome)
        await AppTest.eventually("answered") { model.outgoing?.outcome == .joined }
        XCTAssertEqual(model.outgoing?.answeredName, "Anna's iPhone 17")
        XCTAssertEqual(model.outcomeText(.joined, name: model.outgoing!.answeredName!, mine: false), "Anna's iPhone 17 joined your shared group")
        await AppTest.eventually("nearby reloaded") { model.nearby.map(\.id) == ["demo-mac"] }
    }

    func testAddMyDeviceAnswerSaysItIsNowOneOfYourDevices() async throws {
        // Case: "Add my device" → Add "demo-iphone".
        // Expected: outgoing.mine true; answer name "My iPhone 17"; text "My iPhone 17 is now one of your devices".
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await model.invite(model.nearby[0], mine: true)
        XCTAssertEqual(model.outgoing?.mine, true)
        await AppTest.eventually("answered") { model.outgoing?.outcome == .joined }
        XCTAssertEqual(model.outgoing?.answeredName, "My iPhone 17")
        XCTAssertEqual(model.outcomeText(.joined, name: "My iPhone 17", mine: true), "My iPhone 17 is now one of your devices")
    }

    func testOutcomeTextForEveryOutcome() {
        // Case: each InviteOutcome, for a new person and for my device.
        // Expected: the exact sentence for each; only .joined differs between mine and not mine.
        let model = AppTest.model(phone())
        let rows: [(InviteOutcome, Bool, String)] = [
            (.joined, false, "iPhone 17 joined your shared group"),
            (.joined, true, "iPhone 17 is now one of your devices"),
            (.declined, false, "iPhone 17 said no this time"),
            (.declined, true, "iPhone 17 said no this time"),
            (.busy, false, "iPhone 17 is answering another invitation. Try again in a moment."),
            (.alreadyMember, true, "iPhone 17 is already in your group"),
            (.noAnswer, false, "No answer from iPhone 17. Make sure FaveShare is open on it, then try again."),
            (.failed, true, "iPhone 17 couldn't be added. Try again."),
        ]
        for (o, mine, expected) in rows {
            XCTAssertEqual(model.outcomeText(o, name: "iPhone 17", mine: mine), expected, "\(o) mine=\(mine)")
        }
    }

    func testDeclinedAnswerKeepsDeviceListedAndGroupUnchanged() async throws {
        // Case: the invited device declines.
        // Expected: outcome .declined with the model name as answeredName; "demo-iphone" is still listed;
        // the group still has only this iPhone.
        let core = phone()
        core.demoInviteOutcome = .declined
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await model.invite(model.nearby[0])
        await AppTest.eventually("answered") { model.outgoing?.outcome == .declined }
        XCTAssertEqual(model.outgoing?.answeredName, "iPhone 17")
        await model.reloadNearby()
        XCTAssertTrue(model.nearby.contains { $0.id == "demo-iphone" })
        XCTAssertEqual(model.groupState?.members.count, 1)
    }

    func testAnswerForAnotherInvitationIsIgnored() async throws {
        // Case: inviteAnswered arrives for an id that is not the invitation on screen.
        // Expected: outgoing keeps no outcome and no answered name.
        let model = AppTest.model(phone())
        await model.start()
        model.outgoing = AppModel.Outgoing(invite: OutgoingInvite(id: 7, number: 12), model: "iPhone 17")
        model.handle(.inviteAnswered(id: 8, outcome: .joined, name: "Someone"))
        XCTAssertNil(model.outgoing?.outcome)
        XCTAssertNil(model.outgoing?.answeredName)
    }

    func testAnswerWithNothingOnScreenIsIgnored() async {
        // Case: inviteAnswered with no outgoing invitation (it was cancelled and the sheet closed).
        // Expected: outgoing stays nil; onboarding is not touched.
        let model = AppTest.model(phone())
        await model.start()
        model.onboarding = .welcome
        model.handle(.inviteAnswered(id: 8, outcome: .joined, name: "Someone"))
        XCTAssertNil(model.outgoing)
        XCTAssertEqual(model.onboarding, .welcome)
    }

    func testCancelBeforeAnswerWithdrawsTheInvitation() async throws {
        // Case: Invite, then cancel before the answer arrives.
        // Expected: outgoing is nil at once; no answer arrives later (the mock drops a withdrawn
        // invitation), and the device is still in the Nearby list (it did not join).
        let core = phone()
        core.demoInviteDelay = .milliseconds(150)
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await model.invite(model.nearby[0])
        await model.cancelOutgoing()
        XCTAssertNil(model.outgoing)
        try await Task.sleep(for: .milliseconds(300))
        await model.reloadNearby()
        XCTAssertTrue(model.nearby.contains { $0.id == "demo-iphone" }, "withdrawn invitation must not join")
        let actual1 = try await core.groupState().members.count
        XCTAssertEqual(actual1, 1)
    }

    func testDoneAfterAnswerJustClosesTheSheet() async throws {
        // Case: the answer came (outcome set), then cancelOutgoing (the Done path).
        // Expected: outgoing nil; the device that joined stays joined (not withdrawn).
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await model.invite(model.nearby[0])
        await AppTest.eventually("answered") { model.outgoing?.outcome == .joined }
        await model.cancelOutgoing()
        XCTAssertNil(model.outgoing)
        await model.reloadNearby()
        XCTAssertFalse(model.nearby.contains { $0.id == "demo-iphone" })
    }

    func testInviteUnknownDeviceShowsNotFoundAndReloadsList() async {
        // Case: invite a device that left the network in the meantime (not in the core's list).
        // Expected: no outgoing invitation; the toast says "This item no longer exists."; `nearby` is reloaded
        // to the core's current list.
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        let gone = NearbyDevice(id: "gone", model: "iPhone 15", kind: .iphone, shortCode: "1111", inOtherGroup: false)
        model.nearby = [gone]
        await model.invite(gone)
        XCTAssertNil(model.outgoing)
        XCTAssertEqual(model.toast?.message, "This item no longer exists.")
        XCTAssertEqual(model.nearby.map(\.id), ["demo-iphone", "demo-mac"])
    }

    func testInviteFromTheBackgroundIsRefusedByTheGate() async {
        // Case: the phone core is in the background (gate closed), then Invite.
        // Expected: networkNotAllowed: toast "Sync waits for Wi-Fi. Nothing uses mobile data.", no outgoing.
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await core.setForeground(false)
        await model.invite(model.nearby[0])
        XCTAssertNil(model.outgoing)
        XCTAssertEqual(model.toast?.message, "Sync waits for Wi-Fi. Nothing uses mobile data.")
    }

    func testInviteWithoutSubscriptionOpensPaywallAndSendsNothing() async throws {
        // Case: -LPSubscription inactive, Invite.
        // Expected: showPaywall true, no outgoing; after the mock's delay nothing joined (demo-iphone still listed).
        let core = phone()
        let model = AppTest.model(core, launch: AppTest.launch { $0.subscription = "inactive" })
        await model.start()
        let d = NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false)
        await model.invite(d, mine: true)
        XCTAssertTrue(model.showPaywall)
        XCTAssertNil(model.outgoing)
        try await Task.sleep(for: .milliseconds(150))
        let list = await core.nearbyDevices()
        XCTAssertTrue(list.isEmpty, "a lapsed subscription closes the network gate, so nothing is discovered either")
    }

    func testInvitingFromTheWelcomeScreenMakesAGroupAndClosesOnboarding() async throws {
        // Case: no group yet (welcome screen), Add my device → the other device joins.
        // Expected: onboarding .welcome before; after the answer onboarding is nil, the group exists and it
        // was made by the invite (autoPassword true, no password to reveal).
        let core = phone(hasGroup: false)
        let model = AppTest.model(core)
        await model.start()
        XCTAssertEqual(model.onboarding, .welcome)
        await model.reloadNearby()
        await model.invite(model.nearby[0], mine: true)
        await AppTest.eventually("joined") { model.outgoing?.outcome == .joined }
        XCTAssertNil(model.onboarding)
        await AppTest.eventually("group reloaded") { model.groupState?.hasGroup == true }
        XCTAssertEqual(model.groupState?.autoPassword, true)
        let pw = try await core.revealPassword()
        XCTAssertNil(pw)
    }

    func testDeclinedInviteFromWelcomeKeepsOnboarding() async {
        // Case: no group, invite → declined.
        // Expected: onboarding stays .welcome and there is still no group.
        let core = phone(hasGroup: false)
        core.demoInviteOutcome = .declined
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await model.invite(model.nearby[0])
        await AppTest.eventually("answered") { model.outgoing?.outcome == .declined }
        XCTAssertEqual(model.onboarding, .welcome)
        XCTAssertEqual(model.groupState?.hasGroup, false)
    }

    // MARK: Receiving

    func testInviteReceivedShowsPromptAndClosedHidesIt() async {
        // Case: inviteReceived(A), then inviteClosed for another id, then for A.
        // Expected: incomingInvite is A; still A after the other id; nil after A's close.
        let model = AppTest.model(phone())
        await model.start()
        let a = IncomingInvite(id: 11, fromName: "Wen's Mac", fromKind: .mac, personName: "Wen", people: ["Wen"], number: 3)
        model.handle(.inviteReceived(a))
        XCTAssertEqual(model.incomingInvite, a)
        XCTAssertEqual(a.numberText, "03")
        model.handle(.inviteClosed(id: 12))
        XCTAssertEqual(model.incomingInvite, a)
        model.handle(.inviteClosed(id: 11))
        XCTAssertNil(model.incomingInvite)
    }

    func testBecomingActivePicksUpAPendingInvitation() async {
        // Case: an invitation arrived while the app was in the background (core.pendingInvite).
        // Expected: didBecomeActive shows it (incomingInvite = the pending one).
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        let inv = IncomingInvite(id: 5, fromName: "Anna's iPhone", fromKind: .iphone, personName: "Anna", people: ["Anna"], number: 61)
        core.demoIncoming = inv
        await model.didBecomeActive()
        XCTAssertEqual(model.incomingInvite, inv)
    }

    func testBecomingActiveKeepsTheInvitationOnScreen() async {
        // Case: one invitation is on screen; the core reports a different pending one.
        // Expected: the one on screen stays (no swap under the user's finger).
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        let shown = IncomingInvite(id: 1, fromName: "A", fromKind: .mac, personName: nil, people: [], number: 1)
        model.incomingInvite = shown
        core.demoIncoming = IncomingInvite(id: 2, fromName: "B", fromKind: .mac, personName: nil, people: [], number: 2)
        await model.didBecomeActive()
        XCTAssertEqual(model.incomingInvite?.id, 1)
    }

    func testAcceptAsMyDeviceLinksAndTakesTheInvitersPerson() async throws {
        // Case: "Wen's Mac" invites this iPhone as one of its own devices; Accept (name field hidden, empty).
        // Expected: returns true; prompt closed; Devices tab; onboarding nil; toast
        // "This iPhone is now linked with Wen's Mac"; the person name is the inviter's ("Wen").
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        core.simulateIncomingInvite(mine: true)
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        let inv = try XCTUnwrap(model.incomingInvite)
        XCTAssertTrue(inv.mine)
        let ok = await model.answerInvite(inv, accept: true, name: "")
        XCTAssertTrue(ok)
        XCTAssertNil(model.incomingInvite)
        XCTAssertEqual(model.tab, .devices)
        XCTAssertNil(model.onboarding)
        XCTAssertEqual(model.toast?.message, "This iPhone is now linked with Wen's Mac")
        XCTAssertEqual(model.groupState?.myPersonName, "Wen")
    }

    func testAcceptAsNewPersonUsesTrimmedName() async throws {
        // Case: invited to Wen's shared group; Accept with "  Anna  ".
        // Expected: toast "You joined Wen's shared group"; my person name is "Anna".
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        core.simulateIncomingInvite()
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        let ok = await model.answerInvite(model.incomingInvite!, accept: true, name: "  Anna  ")
        XCTAssertTrue(ok)
        XCTAssertEqual(model.toast?.message, "You joined Wen's shared group")
        XCTAssertEqual(model.groupState?.myPersonName, "Anna")
    }

    func testAcceptAsNewPersonWithBlankNameJoinsWithoutAName() async throws {
        // Case: Accept with a name of only spaces and a newline.
        // Expected: joins (true); no person name (the app sends nil, the core keeps none).
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        core.simulateIncomingInvite()
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        let ok = await model.answerInvite(model.incomingInvite!, accept: true, name: "  \n ")
        XCTAssertTrue(ok)
        XCTAssertNil(model.groupState?.myPersonName)
    }

    func testAcceptFromAPersonWithoutNameNamesTheDevice() async throws {
        // Case: the inviter has no person name ("Studio Mac", person nil).
        // Expected: toast "You joined Studio Mac's shared group".
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        core.simulateIncomingInvite(from: "Studio Mac", person: nil)
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        _ = await model.answerInvite(model.incomingInvite!, accept: true, name: "Bo")
        XCTAssertEqual(model.toast?.message, "You joined Studio Mac's shared group")
    }

    func testDeclineClosesPromptWithoutJoining() async throws {
        // Case: no group (welcome screen), an invitation arrives, Decline.
        // Expected: returns true; prompt nil; still no group; onboarding still .welcome; no toast.
        let core = phone(hasGroup: false)
        let model = AppTest.model(core)
        await model.start()
        core.simulateIncomingInvite()
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        let ok = await model.answerInvite(model.incomingInvite!, accept: false, name: "Anna")
        XCTAssertTrue(ok)
        XCTAssertNil(model.incomingInvite)
        XCTAssertEqual(model.onboarding, .welcome)
        let actual2 = try await core.groupState().hasGroup
        XCTAssertEqual(actual2, false)
        XCTAssertNil(model.toast)
    }

    func testAnsweringAnInvitationThatIsGoneShowsError() async {
        // Case: answer an invitation the core no longer has (it timed out).
        // Expected: returns false; prompt cleared; toast "This item no longer exists."
        let model = AppTest.model(phone())
        await model.start()
        let stale = IncomingInvite(id: 99, fromName: "Wen's Mac", fromKind: .mac, personName: "Wen", people: [], number: 10)
        model.incomingInvite = stale
        let ok = await model.answerInvite(stale, accept: true, name: "")
        XCTAssertFalse(ok)
        XCTAssertNil(model.incomingInvite)
        XCTAssertEqual(model.toast?.message, "This item no longer exists.")
    }

    func testAcceptOnTheRemovedScreenLeavesItForTheApp() async throws {
        // Case: this iPhone was removed by its Mac (start screen with the removed notice), then accepts a
        // nearby "Add my device" invitation.
        // Expected: onboarding .removed before; after Accept onboarding is nil, group exists, not removed.
        let phone = phone(seed: true)
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        MockCore.link(phone, mac)
        let model = AppTest.model(phone)
        await model.start()
        try await mac.removeMember(deviceId: phone.deviceId)
        await AppTest.eventually("removed screen") { model.onboarding == .removed }
        phone.simulateIncomingInvite(mine: true)
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        let ok = await model.answerInvite(model.incomingInvite!, accept: true, name: "")
        XCTAssertTrue(ok)
        XCTAssertNil(model.onboarding)
        XCTAssertEqual(model.groupState?.hasGroup, true)
        XCTAssertEqual(model.groupState?.removedFromGroup, false)
        _ = mac
    }

    func testAcceptAfterLeavingReturnsFromWelcomeToTheApp() async throws {
        // Case: Stop syncing this iPhone (leave) → welcome screen; then accept a shared-group invitation.
        // Expected: onboarding .welcome after leaving; nil after accepting; in a group again.
        let core = phone()
        let model = AppTest.model(core)
        await model.start()
        try await core.leaveGroup()
        await model.reloadGroup()
        XCTAssertEqual(model.onboarding, .welcome)
        core.simulateIncomingInvite()
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        _ = await model.answerInvite(model.incomingInvite!, accept: true, name: "Anna")
        XCTAssertNil(model.onboarding)
        XCTAssertEqual(model.groupState?.hasGroup, true)
    }

    func testLaunchScreenInviteShowsSharedGroupPrompt() async {
        // Case: -LPScreen invite.
        // Expected: Devices tab; an incoming invitation from "Wen's Mac" (not mine) with people ["Wen", "Anna"].
        let model = AppTest.model(phone(), launch: AppTest.launch { $0.screen = "invite" })
        await model.start()
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        XCTAssertEqual(model.tab, .devices)
        XCTAssertEqual(model.incomingInvite?.fromName, "Wen's Mac")
        XCTAssertEqual(model.incomingInvite?.mine, false)
        XCTAssertEqual(model.incomingInvite?.people, ["Wen", "Anna"])
    }

    func testLaunchScreenInviteMineShowsMyDevicePrompt() async {
        // Case: -LPScreen invite-mine.
        // Expected: an incoming "Add my device" invitation (mine true, people ["Wen"]).
        let model = AppTest.model(phone(), launch: AppTest.launch { $0.screen = "invite-mine" })
        await model.start()
        await AppTest.eventually("prompt") { model.incomingInvite != nil }
        XCTAssertEqual(model.incomingInvite?.mine, true)
        XCTAssertEqual(model.incomingInvite?.people, ["Wen"])
    }

    func testLaunchScreenInvitingShowsTheNumber() async {
        // Case: -LPScreen inviting.
        // Expected: Devices tab; outgoing invitation id 1, number "47", model "iPhone 17", no outcome.
        let model = AppTest.model(phone(), launch: AppTest.launch { $0.screen = "inviting" })
        await model.start()
        XCTAssertEqual(model.tab, .devices)
        XCTAssertEqual(model.outgoing?.invite.id, 1)
        XCTAssertEqual(model.outgoing?.invite.numberText, "47")
        XCTAssertEqual(model.outgoing?.model, "iPhone 17")
        XCTAssertNil(model.outgoing?.outcome)
    }
}

@MainActor
final class AppModelInviteCancelTests: XCTestCase {
    func testCancelWithTheShownInvitationAfterTheSheetClearedIt() async throws {
        // Case: the inviting sheet's Cancel: closing the sheet sets outgoing to nil before the cancel task runs;
        // cancelOutgoing gets the invitation the sheet showed.
        // Expected: the invitation is withdrawn anyway: after the mock's answer delay the device has not joined
        // (still listed) and no answer is shown.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        core.demoInviteDelay = .milliseconds(150)
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await model.invite(model.nearby[0])
        let shown = try XCTUnwrap(model.outgoing)
        model.outgoing = nil          // what dismissing the sheet does
        await model.cancelOutgoing(shown)
        try await Task.sleep(for: .milliseconds(300))
        await model.reloadNearby()
        XCTAssertTrue(model.nearby.contains { $0.id == "demo-iphone" })
        XCTAssertNil(model.outgoing)
    }

    func testCancelOfAnOlderInvitationKeepsTheNewOne() async throws {
        // Case: invitation A was cancelled late, after invitation B is already on screen.
        // Expected: B stays on screen (only A is withdrawn).
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        core.demoInviteDelay = .seconds(5)
        let model = AppTest.model(core)
        await model.start()
        await model.reloadNearby()
        await model.invite(model.nearby[0])
        let a = try XCTUnwrap(model.outgoing)
        await model.invite(model.nearby[1])
        let b = try XCTUnwrap(model.outgoing)
        XCTAssertNotEqual(a.id, b.id)
        await model.cancelOutgoing(a)
        XCTAssertEqual(model.outgoing?.id, b.id)
    }

    // MARK: Leave warning on the invited side

    func testLeaveWarningForAddMyDeviceAndForASharedGroup() {
        // Case: the group this iPhone is in when an invitation arrives, for "Add my device" (mine) and for a
        // shared-group invitation: no state, no group, removed, alone, linked with my Mac only, in a shared group.
        // Expected: nil without a state, without a group, when removed or alone (both kinds). Add my device (this
        // iPhone leaves My devices and the shared group): every other device, first three. Shared-group invitation
        // (1.1: My devices stay linked and join too): nil unless in a shared group with other people; then the other
        // people's devices, first three, my own left out (a device without a person id counts as mine).
        func dev(_ name: String, person: String?, this: Bool = false) -> DeviceInfo {
            DeviceInfo(id: "id-\(name)", name: name, kind: .mac, isThisDevice: this, online: true, status: "", favoriteCount: nil,
                       personId: person)
        }
        let me = dev("iPhone", person: "p-me", this: true)
        func g(_ others: [DeviceInfo], has: Bool = true, removed: Bool = false, shared: Bool = false) -> GroupState {
            GroupState(hasGroup: has, members: [me] + others, passwordChangeRecommended: false, removedFromGroup: removed,
                       myPersonId: "p-me", inShared: shared)
        }
        let mac = dev("My Mac", person: "p-me"), old = dev("Old iPad", person: nil)
        let anna = dev("Anna's Mac", person: "p-anna"), annaPhone = dev("Anna's iPhone", person: "p-anna")
        let bo = dev("Bo's Mac", person: "p-bo"), cy = dev("Cy's iPad", person: "p-cy")
        for mine in [true, false] {
            XCTAssertNil(InvitePromptSheet.leaveWarning(nil, mine: mine))
            XCTAssertNil(InvitePromptSheet.leaveWarning(g([mac], has: false, shared: true), mine: mine))
            XCTAssertNil(InvitePromptSheet.leaveWarning(g([mac], removed: true, shared: true), mine: mine))
            XCTAssertNil(InvitePromptSheet.leaveWarning(g([], shared: true), mine: mine))
        }
        XCTAssertEqual(InvitePromptSheet.leaveWarning(g([mac]), mine: true),
                       "This iPhone leaves its current group first and stops syncing with My Mac. To link your own devices again, use Add my device.")
        XCTAssertEqual(InvitePromptSheet.leaveWarning(g([mac, anna, annaPhone, bo], shared: true), mine: true),
                       "This iPhone leaves its current group first and stops syncing with My Mac, Anna's Mac, and Anna's iPhone. To link your own devices again, use Add my device.")
        XCTAssertNil(InvitePromptSheet.leaveWarning(g([mac]), mine: false))
        XCTAssertNil(InvitePromptSheet.leaveWarning(g([mac, anna]), mine: false), "not in a shared group")
        XCTAssertNil(InvitePromptSheet.leaveWarning(g([mac, old], shared: true), mine: false), "only my devices")
        XCTAssertEqual(InvitePromptSheet.leaveWarning(g([mac, old, anna], shared: true), mine: false),
                       "You leave your current shared group and stop syncing with Anna's Mac. Your own devices stay linked.")
        XCTAssertEqual(InvitePromptSheet.leaveWarning(g([mac, anna, annaPhone, bo, cy], shared: true), mine: false),
                       "You leave your current shared group and stop syncing with Anna's Mac, Anna's iPhone, and Bo's Mac. Your own devices stay linked.")
    }
}
