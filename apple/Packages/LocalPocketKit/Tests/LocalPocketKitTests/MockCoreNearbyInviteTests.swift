import XCTest
@testable import LocalPocketKit

/// MockCore's simulated nearby invites (1.1), checked against lp-node `invite.rs`: the nearby
/// list, sending (every outcome, withdrawing, unknown device, off the network), answering
/// (accept, decline, wrong id, answering twice) and the protocol defaults for other cores.
final class MockCoreNearbyInviteTests: XCTestCase {

    private func inviter(hasGroup: Bool = false, outcome: InviteOutcome = .joined) -> MockCore {
        let mac = MockCore(deviceName: "Wen's Mac", kind: .mac, seed: false, hasGroup: hasGroup)
        mac.demoInviteDelay = .milliseconds(20)
        mac.demoInviteOutcome = outcome
        return mac
    }

    /// Waits for the `inviteAnswered` event of `id` and returns its outcome and name.
    private func answer(of id: UInt64, in log: EventLog) async -> (InviteOutcome, String)? {
        _ = await eventually { log.events.contains { if case .inviteAnswered(id, _, _) = $0 { return true }; return false } }
        for e in log.events { if case .inviteAnswered(id, let o, let n) = e { return (o, n) } }
        return nil
    }

    // MARK: Nearby list

    func testNearbyListFollowsTheNetwork() async {
        // Case: the demo nearby list on the network, off it, and on it again.
        // Expected: the two demo devices (iPhone 17 "4821" not in a group, MacBook Air "0937" in
        // another group, takes "Ask to join") while allowed; empty off the network.
        let mac = inviter()
        let expected = [
            NearbyDevice(id: "demo-iphone", model: "iPhone 17", kind: .iphone, shortCode: "4821", inOtherGroup: false),
            NearbyDevice(id: "demo-mac", model: "MacBook Air", kind: .mac, shortCode: "0937", inOtherGroup: true, canAskToJoin: true),
        ]
        let on = await mac.nearbyDevices()
        XCTAssertEqual(on, expected)
        await mac.setNetworkAllowed(false)
        let off = await mac.nearbyDevices()
        XCTAssertEqual(off, [])
        await mac.setNetworkAllowed(true)
        let again = await mac.nearbyDevices()
        XCTAssertEqual(again, expected)
    }

    // MARK: Sending

    func testInviteOffTheNetworkOrToAnUnknownDevice() async {
        // Case: invite while off the network; invite an id that is not in the nearby list.
        // Expected: CoreError.networkNotAllowed; CoreError.notFound (like the core).
        let mac = inviter()
        await assertThrows(.notFound) { try await mac.invite(nearbyId: "nobody", mine: false) }
        await mac.setNetworkAllowed(false)
        await assertThrows(.networkNotAllowed) { try await mac.invite(nearbyId: "demo-iphone", mine: false) }
    }

    func testEveryOutcome() async throws {
        // Case: an invitation to the demo iPhone that ends in each outcome, from a Mac without a group.
        // Expected: number "47"; the answer event carries the outcome and the name: "Anna's iPhone 17"
        // when it joined, else the model "iPhone 17". Only "joined" gives the Mac a group (with an
        // automatic password and nothing to show), removes the iPhone from the nearby list and sends
        // membersChanged and nearbyChanged before the answer.
        for outcome in [InviteOutcome.joined, .declined, .busy, .alreadyMember, .noAnswer, .failed] {
            let mac = inviter(outcome: outcome)
            let log = EventLog(mac)
            let out = try await mac.invite(nearbyId: "demo-iphone", mine: false)
            XCTAssertEqual(out.numberText, "47", "\(outcome)")
            let got = await answer(of: out.id, in: log)
            let joined = outcome == .joined
            XCTAssertEqual(got?.0, outcome, "\(outcome)")
            XCTAssertEqual(got?.1, joined ? "Anna's iPhone 17" : "iPhone 17", "\(outcome)")
            let expectedEvents: [CoreEvent] = joined
                ? [.membersChanged, .nearbyChanged, .inviteAnswered(id: out.id, outcome: outcome, name: "Anna's iPhone 17")]
                : [.inviteAnswered(id: out.id, outcome: outcome, name: "iPhone 17")]
            XCTAssertEqual(log.events, expectedEvents, "\(outcome)")
            let g = try await mac.groupState()
            XCTAssertEqual(g.hasGroup, joined, "\(outcome)")
            XCTAssertEqual(g.autoPassword, joined, "\(outcome)")
            let pw = try await mac.revealPassword()
            XCTAssertNil(pw, "\(outcome)")
            let near = await mac.nearbyDevices().map(\.id)
            XCTAssertEqual(near, joined ? ["demo-mac"] : ["demo-iphone", "demo-mac"], "\(outcome)")
        }
    }

    func testInvitingFromAGroupKeepsItsPassword() async throws {
        // Case: a Mac already in a group (password "harbor-maple-71") invites and the device joins.
        // Expected: still in the group, the password is unchanged and shown, no automatic password.
        let mac = inviter(hasGroup: true)
        let log = EventLog(mac)
        let out = try await mac.invite(nearbyId: "demo-mac", mine: false)
        let got = await answer(of: out.id, in: log)
        XCTAssertEqual(got?.0, .joined)
        XCTAssertEqual(got?.1, "Anna's MacBook Air")
        let g = try await mac.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.autoPassword)
        let pw = try await mac.revealPassword()
        XCTAssertEqual(pw, "harbor-maple-71")
    }

    func testAWithdrawnInvitationEndsWithoutAnAnswer() async throws {
        // Case: invite, then cancelInvite(id) before the answer; cancel an unknown id as well.
        // Expected: (like the core) no inviteAnswered, no group, the device stays nearby; cancelling
        // an unknown id does nothing.
        let mac = inviter()
        mac.demoInviteDelay = .milliseconds(100)
        let log = EventLog(mac)
        let out = try await mac.invite(nearbyId: "demo-iphone", mine: false)
        await mac.cancelInvite(id: out.id)
        await mac.cancelInvite(id: 999_999_999)
        // Wait well past the answer time, with a deadline (nothing should arrive).
        let arrived = await eventually(timeout: 0.5) { !log.events.isEmpty }
        XCTAssertFalse(arrived)
        XCTAssertEqual(log.events, [])
        let g = try await mac.groupState()
        XCTAssertFalse(g.hasGroup)
        let near = await mac.nearbyDevices().count
        XCTAssertEqual(near, 2)
    }

    func testTwoInvitationsAreAnsweredSeparately() async throws {
        // Case: one invitation to each demo device, then the first is withdrawn.
        // Expected: only the second is answered (joined, "Anna's MacBook Air"); the ids differ.
        let mac = inviter()
        mac.demoInviteDelay = .milliseconds(100)
        let log = EventLog(mac)
        let a = try await mac.invite(nearbyId: "demo-iphone", mine: false)
        let b = try await mac.invite(nearbyId: "demo-mac", mine: false)
        XCTAssertNotEqual(a.id, b.id)
        await mac.cancelInvite(id: a.id)
        let got = await answer(of: b.id, in: log)
        XCTAssertEqual(got?.0, .joined)
        XCTAssertEqual(got?.1, "Anna's MacBook Air")
        let answeredA = log.events.contains { if case .inviteAnswered(a.id, _, _) = $0 { return true }; return false }
        XCTAssertFalse(answeredA)
    }

    // MARK: Answering

    func testNoInvitationByDefault() async {
        // Case: a fresh device.
        // Expected: no pending invitation; answering any id is CoreError.notFound.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        let pending = await phone.pendingInvite()
        XCTAssertNil(pending)
        await assertThrows(.notFound) { try await phone.answerInvite(id: 1, accept: true, name: nil) }
    }

    func testSimulatedInvitationIsShown() async throws {
        // Case: simulateIncomingInvite() with the defaults, and with another name and no person.
        // Expected: inviteReceived with that invitation; pending shows it: from "Wen's Mac" (a Mac),
        // person "Wen", people ["Wen", "Anna"], number "47"; without a person, people ["Anna"].
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        let log = EventLog(phone)
        phone.simulateIncomingInvite()
        let invPending = await phone.pendingInvite()
        let inv = try XCTUnwrap(invPending)
        XCTAssertEqual(inv.fromName, "Wen's Mac")
        XCTAssertEqual(inv.fromKind, .mac)
        XCTAssertEqual(inv.personName, "Wen")
        XCTAssertEqual(inv.people, ["Wen", "Anna"])
        XCTAssertEqual(inv.numberText, "47")
        let events = await log.settled(atLeast: 1)
        XCTAssertEqual(events, [.inviteReceived(inv)])
        phone.simulateIncomingInvite(from: "Studio iMac", person: nil)
        let otherPending = await phone.pendingInvite()
        let other = try XCTUnwrap(otherPending)
        XCTAssertEqual(other.fromName, "Studio iMac")
        XCTAssertNil(other.personName)
        XCTAssertEqual(other.people, ["Anna"])
    }

    func testAcceptJoinsAsANewPerson() async throws {
        // Case: an iPhone in no group accepts the invitation with the name "  Anna  ".
        // Expected: inviteClosed, then membersChanged and syncStatusChanged; in a group as "Anna"
        // (trimmed), not removed, no password to show; nothing pending.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        phone.simulateIncomingInvite()
        let invPending = await phone.pendingInvite()
        let inv = try XCTUnwrap(invPending)
        let log = EventLog(phone)
        try await phone.answerInvite(id: inv.id, accept: true, name: "  Anna  ")
        let events = await log.settled(atLeast: 3)
        XCTAssertEqual(events, [.inviteClosed(id: inv.id), .membersChanged, .syncStatusChanged])
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
        XCTAssertEqual(g.myPersonName, "Anna")
        let pw = try await phone.revealPassword()
        XCTAssertNil(pw)
        let pending = await phone.pendingInvite()
        XCTAssertNil(pending)
    }

    func testAcceptNamesForANewPerson() async throws {
        // Case: a device in a group as person "Old" accepts an "Invite to shared group" invitation
        // with a name, a blank name, nil, an empty name and only control characters.
        // Expected: (like the core: accepting leaves the current group, its person name with it)
        // the given name, cleaned ("Anna"); otherwise no person name (nil), never "Old".
        let table: [(String?, String?)] = [("Anna", "Anna"), ("  Anna  ", "Anna"), ("   ", nil), (nil, nil), ("", nil), ("\u{0001}", nil)]
        for (name, expected) in table {
            let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
            try await phone.createGroup(password: "old-group-password", personName: "Old")
            phone.simulateIncomingInvite()
            let invPending = await phone.pendingInvite()
            let inv = try XCTUnwrap(invPending)
            try await phone.answerInvite(id: inv.id, accept: true, name: name)
            let g = try await phone.groupState()
            XCTAssertEqual(g.myPersonName, expected, "\(name ?? "nil")")
        }
    }

    // MARK: "Add my device" (mine)

    func testAMyDeviceInvitationShowsOnlyTheInvitersPerson() async throws {
        // Case: simulateIncomingInvite(mine: true) from "Wen's Mac" (person "Wen"), and with no person.
        // Expected: the prompt says it becomes my device (mine true); people lists only the
        // inviter's person (["Wen"], or [] without one); a shared-group invitation lists ["Wen", "Anna"].
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        phone.simulateIncomingInvite(mine: true)
        let p1 = await phone.pendingInvite()
        let mine = try XCTUnwrap(p1)
        XCTAssertTrue(mine.mine)
        XCTAssertEqual(mine.people, ["Wen"])
        XCTAssertEqual(mine.personName, "Wen")
        phone.simulateIncomingInvite(person: nil, mine: true)
        let p2 = await phone.pendingInvite()
        XCTAssertEqual(try XCTUnwrap(p2).people, [])
        phone.simulateIncomingInvite()
        let p3 = await phone.pendingInvite()
        let shared = try XCTUnwrap(p3)
        XCTAssertFalse(shared.mine)
        XCTAssertEqual(shared.people, ["Wen", "Anna"])
    }

    func testAcceptingMyDeviceInvitationTakesTheInvitersPerson() async throws {
        // Case: per row, a device (with or without its own person name "Old") accepts an "Add my
        // device" invitation from person "Wen" (or from a person without a name), giving a name or not.
        // Expected: (core: "Add my device" keeps the inviter's person name) the person name is the
        // inviter's ("Wen", or nil), whatever name was typed and whatever it had before; in a group,
        // not removed, no password to show.
        let table: [(label: String, before: String?, inviter: String?, typed: String?, expected: String?)] = [
            ("fresh, typed", nil, "Wen", "Anna", "Wen"),
            ("fresh, nothing typed", nil, "Wen", nil, "Wen"),
            ("had Old, typed", "Old", "Wen", "Anna", "Wen"),
            ("had Old, inviter unnamed", "Old", nil, "Anna", nil),
        ]
        for row in table {
            let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: row.before != nil)
            if let b = row.before { try await phone.setPersonName(b) }
            phone.simulateIncomingInvite(person: row.inviter, mine: true)
            let pending = await phone.pendingInvite()
            let inv = try XCTUnwrap(pending, row.label)
            try await phone.answerInvite(id: inv.id, accept: true, name: row.typed)
            let g = try await phone.groupState()
            XCTAssertTrue(g.hasGroup, row.label)
            XCTAssertFalse(g.removedFromGroup, row.label)
            XCTAssertEqual(g.myPersonName, row.expected, row.label)
            let pw = try await phone.revealPassword()
            XCTAssertNil(pw, row.label)
        }
    }

    func testDecliningMyDeviceInvitationKeepsEverything() async throws {
        // Case: a device in a group as "Old" declines an "Add my device" invitation.
        // Expected: only inviteClosed; still in its group as "Old", password still shown.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        try await phone.setPersonName("Old")
        phone.simulateIncomingInvite(mine: true)
        let pending = await phone.pendingInvite()
        let inv = try XCTUnwrap(pending)
        let log = EventLog(phone)
        try await phone.answerInvite(id: inv.id, accept: false, name: "Anna")
        let events = await log.settled(atLeast: 1)
        XCTAssertEqual(events, [.inviteClosed(id: inv.id)])
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertEqual(g.myPersonName, "Old")
        let pw = try await phone.revealPassword()
        XCTAssertEqual(pw, "harbor-maple-71")
    }

    func testSendingMyDeviceVersusSharedGroupInvitations() async throws {
        // Case: each outcome × mine true/false sent to the demo iPhone.
        // Expected: joined → the answer names the device "My iPhone 17" (mine) or "Anna's iPhone 17"
        // (shared group); every other outcome names the model "iPhone 17"; only joined gives a group.
        for mine in [true, false] {
            for outcome in [InviteOutcome.joined, .declined, .busy, .alreadyMember, .noAnswer, .failed] {
                let mac = inviter(outcome: outcome)
                let log = EventLog(mac)
                let out = try await mac.invite(nearbyId: "demo-iphone", mine: mine)
                let got = await answer(of: out.id, in: log)
                let label = "mine \(mine), \(outcome)"
                let name = outcome == .joined ? (mine ? "My iPhone 17" : "Anna's iPhone 17") : "iPhone 17"
                XCTAssertEqual(got?.0, outcome, label)
                XCTAssertEqual(got?.1, name, label)
                let g = try await mac.groupState()
                XCTAssertEqual(g.hasGroup, outcome == .joined, label)
            }
        }
    }

    func testMyDeviceInvitationFollowsTheSameGateAndWithdrawal() async throws {
        // Case: a "mine" invitation off the network, to an unknown device, and withdrawn before the answer.
        // Expected: networkNotAllowed; notFound; withdrawn → no answer and no group.
        let mac = inviter()
        await assertThrows(.notFound) { try await mac.invite(nearbyId: "nobody", mine: true) }
        mac.demoInviteDelay = .milliseconds(100)
        let log = EventLog(mac)
        let out = try await mac.invite(nearbyId: "demo-iphone", mine: true)
        await mac.cancelInvite(id: out.id)
        let arrived = await eventually(timeout: 0.5) { !log.events.isEmpty }
        XCTAssertFalse(arrived)
        let g = try await mac.groupState()
        XCTAssertFalse(g.hasGroup)
        await mac.setNetworkAllowed(false)
        await assertThrows(.networkNotAllowed) { try await mac.invite(nearbyId: "demo-iphone", mine: true) }
    }

    func testAcceptingLeavesARemovedState() async throws {
        // Case: an iPhone removed from its group accepts an invitation.
        // Expected: a member again (hasGroup, not removed).
        let mac = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        MockCore.link(mac, phone)
        try await mac.removeMember(deviceId: phone.deviceId)
        phone.simulateIncomingInvite()
        let invPending = await phone.pendingInvite()
        let inv = try XCTUnwrap(invPending)
        try await phone.answerInvite(id: inv.id, accept: true, name: nil)
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
    }

    func testDeclineClosesWithoutJoining() async throws {
        // Case: decline the invitation.
        // Expected: only inviteClosed; still no group; nothing pending.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        phone.simulateIncomingInvite()
        let invPending = await phone.pendingInvite()
        let inv = try XCTUnwrap(invPending)
        let log = EventLog(phone)
        try await phone.answerInvite(id: inv.id, accept: false, name: "Anna")
        let events = await log.settled(atLeast: 1)
        XCTAssertEqual(events, [.inviteClosed(id: inv.id)])
        let g = try await phone.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertNil(g.myPersonName)
        let pending = await phone.pendingInvite()
        XCTAssertNil(pending)
    }

    func testAnInvitationIsAnsweredOnce() async throws {
        // Case, per row: answer with a wrong id (accept), then the right id (accept or decline),
        // then the right id again (accept and decline).
        // Expected: the wrong id is CoreError.notFound and leaves the invitation pending; the first
        // right answer works; every later answer is CoreError.notFound (it is used up).
        for firstAccept in [true, false] {
            let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
            phone.simulateIncomingInvite()
            let invPending = await phone.pendingInvite()
            let inv = try XCTUnwrap(invPending)
            await assertThrows(.notFound, "wrong id") { try await phone.answerInvite(id: inv.id &+ 1, accept: true, name: nil) }
            let still = await phone.pendingInvite()
            XCTAssertEqual(still, inv)
            try await phone.answerInvite(id: inv.id, accept: firstAccept, name: nil)
            await assertThrows(.notFound, "again, accept") { try await phone.answerInvite(id: inv.id, accept: true, name: nil) }
            await assertThrows(.notFound, "again, decline") { try await phone.answerInvite(id: inv.id, accept: false, name: nil) }
            let g = try await phone.groupState()
            XCTAssertEqual(g.hasGroup, firstAccept)
        }
    }

    func testANewerInvitationReplacesTheOlder() async throws {
        // Case: two simulated invitations in a row; answer the first one.
        // Expected: only the newer is pending (one invitation on screen); the older id is CoreError.notFound.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        phone.simulateIncomingInvite(from: "First")
        let firstPending = await phone.pendingInvite()
        let first = try XCTUnwrap(firstPending)
        phone.simulateIncomingInvite(from: "Second")
        let secondPending = await phone.pendingInvite()
        let second = try XCTUnwrap(secondPending)
        XCTAssertEqual(second.fromName, "Second")
        if first.id != second.id {
            await assertThrows(.notFound) { try await phone.answerInvite(id: first.id, accept: true, name: nil) }
        }
        try await phone.answerInvite(id: second.id, accept: false, name: nil)
    }

    func testLeavingAnInviteGroupClearsTheAutomaticPassword() async throws {
        // Case: a Mac whose group was made by an invite leaves, then creates a group with a password.
        // Expected: after leaving no automatic password; the new group shows its password.
        let mac = inviter()
        let log = EventLog(mac)
        let out = try await mac.invite(nearbyId: "demo-iphone", mine: false)
        _ = await answer(of: out.id, in: log)
        let auto = try await mac.groupState().autoPassword
        XCTAssertTrue(auto)
        try await mac.leaveGroup()
        let afterLeave = try await mac.groupState().autoPassword
        XCTAssertFalse(afterLeave)
        try await mac.createGroup(password: "a-password-again")
        let g = try await mac.groupState()
        XCTAssertFalse(g.autoPassword)
        let pw = try await mac.revealPassword()
        XCTAssertEqual(pw, "a-password-again")
    }

    // MARK: Protocol defaults (cores without nearby invites)

    func testProtocolDefaults() async {
        // Case: a core that implements none of the nearby-invite members.
        // Expected: nothing nearby, nothing pending; invite and answer throw CoreError.notFound;
        // cancel does nothing.
        let core = StubCore()
        let near = await core.nearbyDevices()
        XCTAssertEqual(near, [])
        let pending = await core.pendingInvite()
        XCTAssertNil(pending)
        await assertThrows(.notFound) { try await core.invite(nearbyId: "x", mine: false) }
        await assertThrows(.notFound) { try await core.invite(nearbyId: "x", mine: true) }
        await assertThrows(.notFound) { try await core.answerInvite(id: 1, accept: true, name: "A") }
        await core.cancelInvite(id: 1)
    }
}
