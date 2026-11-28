import XCTest
@testable import LocalPocketKit

/// MockCore's simulated "Ask to join" (1.2): which nearby devices take requests, asking (every
/// outcome, withdrawing, unknown or group-less device, off the network), answering a request
/// here (accept, decline, wrong id, withdrawn), the new models, and the protocol defaults.
final class MockCoreAskToJoinTests: XCTestCase {

    private func asker(hasGroup: Bool = false, outcome: InviteOutcome = .joined) -> MockCore {
        let core = MockCore(deviceName: "Lin's iPhone", kind: .iphone, seed: false, hasGroup: hasGroup)
        core.demoJoinDelay = .milliseconds(20)
        core.demoJoinOutcome = outcome
        return core
    }

    /// Waits for the `joinRequestAnswered` event of `id` and returns its outcome.
    private func answer(of id: UInt64, in log: EventLog) async -> InviteOutcome? {
        _ = await eventually { log.events.contains { if case .joinRequestAnswered(id, _) = $0 { return true }; return false } }
        for e in log.events { if case .joinRequestAnswered(id, let o) = e { return o } }
        return nil
    }

    // MARK: Models

    func testModelsAndNumberText() {
        // Case: request numbers 0, 7, 58 and 99; a NearbyDevice built without canAskToJoin.
        // Expected: "00", "07", "58", "99" on both request types; canAskToJoin defaults to false.
        for (n, t) in [(0, "00"), (7, "07"), (58, "58"), (99, "99")] {
            XCTAssertEqual(OutgoingJoinRequest(id: 1, number: n).numberText, t)
            XCTAssertEqual(IncomingJoinRequest(id: 1, fromName: "Anna", fromKind: .iphone, number: n).numberText, t)
        }
        XCTAssertFalse(NearbyDevice(id: "x", model: "iPad", kind: .ipad, shortCode: nil, inOtherGroup: true).canAskToJoin)
        XCTAssertTrue(NearbyDevice(id: "x", model: "iPad", kind: .ipad, shortCode: nil, inOtherGroup: true, canAskToJoin: true).canAskToJoin)
        let r = IncomingJoinRequest(id: 9, fromName: "Anna", fromKind: .mac, number: 3)
        XCTAssertEqual(r.id, 9)
        XCTAssertEqual(CoreEvent.joinRequestReceived(r), .joinRequestReceived(r))
        XCTAssertNotEqual(CoreEvent.joinRequestClosed(id: 1), .joinRequestClosed(id: 2))
        XCTAssertEqual(CoreEvent.joinRequestAnswered(id: 1, outcome: .busy), .joinRequestAnswered(id: 1, outcome: .busy))
    }

    func testOnlyDevicesInAGroupTakeRequests() async {
        // Case: the demo nearby list.
        // Expected: the MacBook Air (in a group) takes requests; the iPhone 17 (no group) does not.
        let core = asker()
        let near = await core.nearbyDevices()
        XCTAssertEqual(near.filter(\.canAskToJoin).map(\.id), ["demo-mac"])
    }

    // MARK: Asking

    func testAcceptedRequestJoinsSharedGroupAsNewPersonWithName() async throws {
        // Case: a device with no group asks the MacBook Air as " Lin "; the member accepts.
        // Expected: number 58; joinRequestAnswered(.joined); then a shared group (isTeam, inShared), my name "Lin",
        // no password to show, the MacBook Air left the nearby list; membersChanged and nearbyChanged emitted.
        let core = asker()
        let log = EventLog(core)
        let out = try await core.askToJoin(nearbyId: "demo-mac", name: " Lin ")
        XCTAssertEqual(out.numberText, "58")
        let o = await answer(of: out.id, in: log)
        XCTAssertEqual(o, .joined)
        let g = try await core.groupState()
        XCTAssertTrue(g.hasGroup && g.isTeam && g.inShared)
        XCTAssertEqual(g.myPersonName, "Lin")
        let pw = try await core.revealPassword()
        XCTAssertNil(pw)
        let near = await core.nearbyDevices()
        XCTAssertFalse(near.contains { $0.id == "demo-mac" })
        XCTAssertTrue(log.events.contains(.membersChanged))
        XCTAssertTrue(log.events.contains(.nearbyChanged))
    }

    func testJoiningKeepsExistingNameWhenNoneGiven() async throws {
        // Case: a device in its own group named "Wen" asks with no name.
        // Expected: joined; my name stays "Wen".
        let core = asker(hasGroup: true)
        try await core.setPersonName("Wen")
        let log = EventLog(core)
        let out = try await core.askToJoin(nearbyId: "demo-mac", name: nil)
        _ = await answer(of: out.id, in: log)
        let g = try await core.groupState()
        XCTAssertEqual(g.myPersonName, "Wen")
        XCTAssertTrue(g.inShared)
    }

    func testEveryOtherOutcomeChangesNothing() async throws {
        // Case: declined, busy, alreadyMember, noAnswer and failed answers to a device with no group.
        // Expected: each arrives as joinRequestAnswered with that outcome; still no group; the MacBook Air stays listed.
        for outcome in [InviteOutcome.declined, .busy, .alreadyMember, .noAnswer, .failed] {
            let core = asker(outcome: outcome)
            let log = EventLog(core)
            let out = try await core.askToJoin(nearbyId: "demo-mac", name: "Lin")
            let o = await answer(of: out.id, in: log)
            XCTAssertEqual(o, outcome)
            let g = try await core.groupState()
            XCTAssertFalse(g.hasGroup, "\(outcome)")
            let near = await core.nearbyDevices()
            XCTAssertTrue(near.contains { $0.id == "demo-mac" })
        }
    }

    func testWithdrawnRequestGetsNoAnswer() async throws {
        // Case: ask, then cancelJoinRequest before the answer; cancel an unknown id too.
        // Expected: no joinRequestAnswered event arrives and no group is made; the unknown cancel does nothing.
        let core = asker()
        let log = EventLog(core)
        let out = try await core.askToJoin(nearbyId: "demo-mac", name: nil)
        await core.cancelJoinRequest(id: out.id)
        await core.cancelJoinRequest(id: 12345)
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertFalse(log.events.contains { if case .joinRequestAnswered = $0 { return true }; return false })
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
    }

    func testAskingTheWrongDeviceOrOffTheNetworkThrows() async {
        // Case: ask an unknown id, the iPhone 17 (no group), then while off the network and while sync is paused.
        // Expected: notFound, notFound, networkNotAllowed, networkNotAllowed.
        let core = asker()
        await assertThrows(.notFound) { try await core.askToJoin(nearbyId: "nope", name: nil) }
        await assertThrows(.notFound) { try await core.askToJoin(nearbyId: "demo-iphone", name: nil) }
        await core.setNetworkAllowed(false)
        await assertThrows(.networkNotAllowed) { try await core.askToJoin(nearbyId: "demo-mac", name: nil) }
        await core.setNetworkAllowed(true)
        var s = await core.settings()
        s.syncPaused = true
        try? await core.updateSettings(s)
        await assertThrows(.networkNotAllowed) { try await core.askToJoin(nearbyId: "demo-mac", name: nil) }
    }

    // MARK: Answering a request here

    func testAcceptAdmitsANewPerson() async throws {
        // Case: a member device gets a request from "Anna" and accepts.
        // Expected: pendingJoinRequest shows it (number 58) until answered; joinRequestClosed then membersChanged;
        // afterwards nothing pending and the group is shared.
        let core = MockCore(deviceName: "Wen's Mac", kind: .mac, seed: false, hasGroup: true)
        let log = EventLog(core)
        core.simulateIncomingJoinRequest(from: "Anna", kind: .iphone)
        let pending = await core.pendingJoinRequest()
        let req = try XCTUnwrap(pending)
        XCTAssertEqual(req.fromName, "Anna")
        XCTAssertEqual(req.fromKind, .iphone)
        XCTAssertEqual(req.numberText, "58")
        try await core.answerJoinRequest(id: req.id, accept: true)
        let after = await core.pendingJoinRequest()
        XCTAssertNil(after)
        let events = await log.settled(atLeast: 3)
        XCTAssertEqual(events, [.joinRequestReceived(req), .joinRequestClosed(id: req.id), .membersChanged])
        let g = try await core.groupState()
        XCTAssertTrue(g.inShared)
    }

    func testDeclineWrongIdAndAnsweringTwice() async throws {
        // Case: a request arrives; answer a wrong id; decline; decline again.
        // Expected: the wrong id throws notFound and keeps the request; decline closes it without changing the group;
        // the second answer throws notFound.
        let core = MockCore(deviceName: "Wen's Mac", kind: .mac, seed: false, hasGroup: true)
        core.simulateIncomingJoinRequest()
        let req = try XCTUnwrap(core.demoIncomingJoin)
        await assertThrows(.notFound) { try await core.answerJoinRequest(id: req.id &+ 1, accept: true) }
        let still = await core.pendingJoinRequest()
        XCTAssertEqual(still, req)
        try await core.answerJoinRequest(id: req.id, accept: false)
        let g = try await core.groupState()
        XCTAssertFalse(g.inShared)
        await assertThrows(.notFound) { try await core.answerJoinRequest(id: req.id, accept: false) }
    }

    func testWithdrawnRequestClosesHere() async throws {
        // Case: a request shows, then the asking side withdraws it; a late accept follows.
        // Expected: joinRequestClosed(id) and nothing pending; the late accept throws notFound.
        let core = MockCore(deviceName: "Wen's Mac", kind: .mac, seed: false, hasGroup: true)
        let log = EventLog(core)
        core.simulateIncomingJoinRequest()
        let req = try XCTUnwrap(core.demoIncomingJoin)
        core.simulateJoinRequestClosed()
        core.simulateJoinRequestClosed()   // nothing left to close: no second event
        let events = await log.settled(atLeast: 2)
        XCTAssertEqual(events, [.joinRequestReceived(req), .joinRequestClosed(id: req.id)])
        let pending = await core.pendingJoinRequest()
        XCTAssertNil(pending)
        await assertThrows(.notFound) { try await core.answerJoinRequest(id: req.id, accept: true) }
    }

    // MARK: Demo teammates

    func testDemoTeammatesListAnnaAndRemovePersonDropsBoth() async throws {
        // Case: demoTeammates on a mock with a group; then removePerson("p-anna").
        // Expected: Anna's two devices listed under her person (shared group, isTeam); after removal they are gone
        // and the group is no longer shared.
        let core = MockCore(deviceName: "Wen's Mac", kind: .mac, seed: false, hasGroup: true)
        core.demoTeammates = true
        let g = try await core.groupState()
        let anna = try XCTUnwrap(g.people.first { !$0.isMe })
        XCTAssertEqual(anna.id, MockCore.demoTeammateId)
        XCTAssertEqual(anna.name, "Anna")
        XCTAssertEqual(anna.devices.map(\.name), ["Anna's iPhone", "Anna's MacBook"])
        XCTAssertTrue(g.isTeam && g.inShared)
        try await core.removePerson(personId: MockCore.demoTeammateId)
        let after = try await core.groupState()
        XCTAssertEqual(after.members.count, 1)
        XCTAssertFalse(after.inShared)
    }

    // MARK: Protocol defaults

    func testProtocolDefaults() async {
        // Case: a core that implements none of the Ask to join members.
        // Expected: nothing pending; askToJoin and answerJoinRequest throw notFound; cancel does nothing.
        let core = StubCore()
        let pending = await core.pendingJoinRequest()
        XCTAssertNil(pending)
        await assertThrows(.notFound) { try await core.askToJoin(nearbyId: "x", name: "A") }
        await assertThrows(.notFound) { try await core.answerJoinRequest(id: 1, accept: true) }
        await core.cancelJoinRequest(id: 1)
    }
}
