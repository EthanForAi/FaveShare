import XCTest
import LocalPocketKit
@testable import LocalPocketiOS

/// "Ask to join" on the iPhone (MockCore): the joinable list, asking (every outcome, cancel,
/// errors), answering a request here, the no-password create flow, and removing only whole
/// teammates.
@MainActor
final class AppModelAskToJoinTests: XCTestCase {
    private let teamMac = NearbyDevice(id: "demo-mac", model: "MacBook Air", kind: .mac, shortCode: "0937", inOtherGroup: true, canAskToJoin: true)

    private func phone(hasGroup: Bool = false, outcome: InviteOutcome = .joined) -> MockCore {
        let c = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: hasGroup)
        c.demoJoinDelay = .milliseconds(60)
        c.demoJoinOutcome = outcome
        return c
    }

    // MARK: Asking

    func testJoinableListsOnlyDevicesInAGroup() async {
        // Case: the mock's two nearby devices.
        // Expected: only "demo-mac" (MacBook Air, in a shared group) is joinable.
        let m = AppTest.model(phone())
        await m.start()
        await m.reloadNearby()
        XCTAssertEqual(m.joinable.map(\.id), ["demo-mac"])
    }

    func testAskFromWelcomeJoinsAndClosesOnboarding() async throws {
        // Case: no group (welcome screen); Ask to join the MacBook Air as " Lin "; accepted.
        // Expected: waiting with number 58 for "MacBook Air"; then outcome joined and
        // "You joined the shared group on MacBook Air"; onboarding closes; a shared group named "Lin".
        let core = phone()
        let m = AppTest.model(core)
        await m.start()
        XCTAssertEqual(m.onboarding, .welcome)
        await m.askToJoin(teamMac, name: " Lin ")
        let waiting = try XCTUnwrap(m.outgoingJoin)
        XCTAssertEqual(waiting.request.numberText, "58")
        XCTAssertEqual(waiting.model, "MacBook Air")
        await AppTest.eventually("joined") { m.outgoingJoin?.outcome == .joined }
        XCTAssertEqual(m.joinOutcomeText(.joined, model: "MacBook Air"), "You joined the shared group on MacBook Air")
        XCTAssertNil(m.onboarding)
        await AppTest.eventually("in a shared group") { m.groupState?.inShared == true }
        XCTAssertEqual(m.groupState?.myPersonName, "Lin")
    }

    func testDeclinedAndBusyKeepWelcome() async {
        // Case: no group; the request is declined, then (another phone) the member is busy.
        // Expected: the outcome texts "MacBook Air said no this time" / "MacBook Air is answering someone else.
        // Try again in a moment."; onboarding stays .welcome; no group.
        for (o, text) in [(InviteOutcome.declined, "MacBook Air said no this time"),
                          (.busy, "MacBook Air is answering someone else. Try again in a moment.")] {
            let m = AppTest.model(phone(outcome: o))
            await m.start()
            await m.askToJoin(teamMac)
            await AppTest.eventually("answer") { m.outgoingJoin?.outcome == o }
            XCTAssertEqual(m.joinOutcomeText(o, model: "MacBook Air"), text)
            await AppTest.settle(150)
            XCTAssertEqual(m.onboarding, .welcome)
            XCTAssertEqual(m.groupState?.hasGroup, false)
        }
    }

    func testOutcomeTextsForEveryOutcome() {
        // Case: every InviteOutcome for "Pad".
        // Expected: the exact sentence in each row.
        let m = AppTest.model(phone())
        let rows: [(InviteOutcome, String)] = [
            (.joined, "You joined the shared group on Pad"), (.declined, "Pad said no this time"),
            (.busy, "Pad is answering someone else. Try again in a moment."), (.alreadyMember, "You're already in this group"),
            (.noAnswer, "No answer from Pad. Make sure FaveShare is open on it, then try again."),
            (.failed, "Couldn't join through Pad. Try again."),
        ]
        for (o, t) in rows { XCTAssertEqual(m.joinOutcomeText(o, model: "Pad"), t, "\(o)") }
    }

    func testCancelBeforeAnswerWithdraws() async {
        // Case: ask, then Cancel request on the sheet that showed it.
        // Expected: outgoingJoin nil; no answer arrives later; still no group.
        let m = AppTest.model(phone())
        await m.start()
        await m.askToJoin(teamMac)
        let shown = m.outgoingJoin
        await m.cancelOutgoingJoin(shown)
        XCTAssertNil(m.outgoingJoin)
        await AppTest.settle(250)
        XCTAssertNil(m.outgoingJoin)
        XCTAssertEqual(m.groupState?.hasGroup, false)
    }

    func testAnswerForAnotherRequestIsIgnored() async {
        // Case: joinRequestAnswered for another id, then for the one on screen.
        // Expected: the first changes nothing; the second sets the outcome.
        let m = AppTest.model(phone())
        await m.start()
        m.outgoingJoin = .init(request: OutgoingJoinRequest(id: 7, number: 3), model: "MacBook Air")
        m.handle(.joinRequestAnswered(id: 8, outcome: .joined))
        XCTAssertNil(m.outgoingJoin?.outcome)
        m.handle(.joinRequestAnswered(id: 7, outcome: .noAnswer))
        XCTAssertEqual(m.outgoingJoin?.outcome, .noAnswer)
    }

    func testAskingOffWiFiOrADeviceWithoutGroupFails() async {
        // Case: ask the iPhone 17 (no group); then ask with the network off.
        // Expected: "This item no longer exists." then the network message; no sheet.
        let core = phone()
        let m = AppTest.model(core)
        await m.start()
        await m.askToJoin(NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: nil, inOtherGroup: false))
        XCTAssertNil(m.outgoingJoin)
        XCTAssertEqual(m.toast?.message, CoreError.notFound.errorDescription)
        await core.setNetworkAllowed(false)
        await m.askToJoin(teamMac)
        XCTAssertNil(m.outgoingJoin)
        XCTAssertEqual(m.toast?.message, CoreError.networkNotAllowed.errorDescription)
    }

    // MARK: Answering a request here

    func testIncomingRequestAcceptAdmitsNewPerson() async throws {
        // Case: in a group; "Anna" asks to join; Accept.
        // Expected: incomingJoin shows Anna (58); after Accept it is gone, toast "Anna joined your shared group",
        // the group is shared.
        let core = phone(hasGroup: true)
        let m = AppTest.model(core)
        await m.start()
        core.simulateIncomingJoinRequest(from: "Anna")
        await AppTest.eventually("prompt") { m.incomingJoin != nil }
        let req = try XCTUnwrap(m.incomingJoin)
        XCTAssertEqual(req.numberText, "58")
        let ok = await m.answerJoinRequest(req, accept: true)
        XCTAssertTrue(ok)
        XCTAssertNil(m.incomingJoin)
        XCTAssertEqual(m.toast?.message, "Anna joined your shared group")
        XCTAssertEqual(m.groupState?.inShared, true)
    }

    func testIncomingRequestDeclineAndWithdrawn() async throws {
        // Case: a request is declined; a second one is withdrawn by the asker, then accepted late.
        // Expected: decline closes it (true, not shared); the withdrawn one closes on joinRequestClosed and the
        // late accept returns false with "This item no longer exists."
        let core = phone(hasGroup: true)
        let m = AppTest.model(core)
        await m.start()
        core.simulateIncomingJoinRequest()
        await AppTest.eventually("prompt") { m.incomingJoin != nil }
        let first = try XCTUnwrap(m.incomingJoin)
        let declined = await m.answerJoinRequest(first, accept: false)
        XCTAssertTrue(declined)
        XCTAssertEqual(m.groupState?.inShared, false)
        core.simulateIncomingJoinRequest()
        await AppTest.eventually("second prompt") { m.incomingJoin != nil && m.incomingJoin?.id != first.id }
        let second = try XCTUnwrap(m.incomingJoin)
        core.simulateJoinRequestClosed()
        await AppTest.eventually("closed") { m.incomingJoin == nil }
        let late = await m.answerJoinRequest(second, accept: true)
        XCTAssertFalse(late)
        XCTAssertEqual(m.toast?.message, CoreError.notFound.errorDescription)
    }

    func testBecomingActivePicksUpAPendingRequest() async {
        // Case: a request arrived while the app was in the background (core.pendingJoinRequest).
        // Expected: didBecomeActive shows it.
        let core = phone(hasGroup: true)
        let m = AppTest.model(core)
        await m.start()
        core.demoIncomingJoin = IncomingJoinRequest(id: 9, fromName: "Bo", fromKind: .mac, number: 12)
        await m.didBecomeActive()
        XCTAssertEqual(m.incomingJoin?.fromName, "Bo")
    }

    func testAcceptingWithoutSubscriptionOpensPaywallAndKeepsRequest() async throws {
        // Case: subscription inactive; a request arrives; Accept, then Decline.
        // Expected: Accept → paywall, false, still pending in the core; Decline still works.
        let core = phone(hasGroup: true)
        let m = AppTest.model(core, launch: AppTest.launch { $0.subscription = "inactive" })
        await m.start()
        core.simulateIncomingJoinRequest()
        await AppTest.eventually("prompt") { m.incomingJoin != nil }
        let req = try XCTUnwrap(m.incomingJoin)
        let a = await m.answerJoinRequest(req, accept: true)
        XCTAssertFalse(a)
        XCTAssertTrue(m.showPaywall)
        let pending = await core.pendingJoinRequest()
        XCTAssertEqual(pending?.id, req.id)
        let d = await m.answerJoinRequest(req, accept: false)
        XCTAssertTrue(d)
    }

    // MARK: Creating a group, removing teammates

    func testCreateGroupNeedsNoPassword() async throws {
        // Case: This is my first device › Create group with name " Wen " (no password field).
        // Expected: nil (no error); a group named "Wen"; the core got a random 32-character password.
        let core = phone()
        let m = AppTest.model(core)
        await m.start()
        let err = await m.createGroup(personName: " Wen ")
        XCTAssertNil(err)
        XCTAssertEqual(m.groupState?.hasGroup, true)
        XCTAssertEqual(m.groupState?.myPersonName, "Wen")
        let pw = try await core.revealPassword()
        XCTAssertEqual(pw?.count, 32)
    }

    func testTeammateDeviceIsNeverRemovedAlone() async throws {
        // Case: a group with Anna (two devices, -LPMockTeam); removeDevice on Anna's iPhone; then Remove Anna.
        // Expected: isMine false for Anna's devices; removeDevice does nothing (both still listed, no toast);
        // removePerson drops both.
        let core = phone(hasGroup: true)
        core.demoTeammates = true
        let m = AppTest.model(core)
        await m.start()
        let anna = try XCTUnwrap(m.groupState?.members.first { $0.id == "demo-anna-iphone" })
        XCTAssertFalse(AppModel.isMine(anna, in: m.groupState))
        XCTAssertTrue(AppModel.isMine(try XCTUnwrap(m.groupState?.members.first(where: \.isThisDevice)), in: m.groupState))
        await m.removeDevice(anna)
        await m.reloadGroup()
        XCTAssertEqual(m.groupState?.members.count, 3)
        XCTAssertNil(m.toast)
        try await core.removePerson(personId: MockCore.demoTeammateId)
        await m.reloadGroup()
        XCTAssertEqual(m.groupState?.members.count, 1)
    }
}
