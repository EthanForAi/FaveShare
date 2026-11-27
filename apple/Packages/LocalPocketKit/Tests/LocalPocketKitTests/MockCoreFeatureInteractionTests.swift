import XCTest
@testable import LocalPocketKit

/// How MockCore's features combine (owner's request: interactions, not only each feature alone):
/// invites × joining × removal/leaving × History × the network gate × device and person names.
/// MockCore has no persons (every member is this person's device) and does not simulate the
/// clipboard offer between devices, so Team/"Only me" filtering and received clips are covered
/// by the Rust core's tests, not here.
final class MockCoreFeatureInteractionTests: XCTestCase {
    private let macEndpoint = PeerEndpoint(host: "macbook.local", port: 47_600, name: "MacBook", kind: .mac, shortCode: "4F2K", groupTag: nil)

    private func pair(phoneSeeded: Bool = true, phoneInGroup: Bool = true) -> (mac: MockCore, phone: MockCore) {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: phoneSeeded, hasGroup: phoneInGroup)
        mac.syncDelay = .milliseconds(20)
        phone.syncDelay = .milliseconds(20)
        MockCore.link(mac, phone)
        return (mac, phone)
    }

    // MARK: History × joining (never synced)

    func testHistoryNeverReachesADeviceThatJustJoinedByInviteCode() async throws {
        // Case: the Mac copies "secret-token-123"; an empty iPhone joins with the Mac's invite code;
        // both sync now.
        // Expected: the iPhone has the Mac's favorites but none of its History (0 clips), and the
        // Mac's History still has the clip.
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        _ = try await mac.recordClip(NewClip(content: .text("secret-token-123"), sourceApp: "Terminal"))
        try await phone.joinWithInvite(endpoint: macEndpoint, code: "K7Q2-M9XD", name: nil)
        await mac.syncNow()
        let phoneClips = try await phone.history(search: "")
        XCTAssertEqual(phoneClips.count, 0)
        let favorites = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(favorites, 8)
        let macClip = try await mac.history(search: "secret-token").map(\.text)
        XCTAssertEqual(macClip, ["secret-token-123"])
    }

    func testHistoryNeverReachesADeviceThatAcceptedANearbyInvite() async throws {
        // Case: a linked iPhone without a group accepts a (simulated) nearby invitation; the Mac then
        // copies a clip and adds a favorite, and syncs.
        // Expected: the favorite arrives on the iPhone; the clip does not (its History keeps only
        // its own seeded clip).
        let (mac, phone) = pair(phoneInGroup: false)
        phone.simulateIncomingInvite()
        let pending = await phone.pendingInvite()
        let inv = try XCTUnwrap(pending)
        try await phone.answerInvite(id: inv.id, accept: true, name: "Anna")
        _ = try await mac.recordClip(NewClip(content: .text("copied after the invite"), sourceApp: nil))
        let id = try await mac.createText(title: nil, body: "Shared after the invite", kind: .text, collectionId: nil)
        let arrived = await eventually { (try? await phone.favorite(id: id)) != nil }
        XCTAssertTrue(arrived)
        let clips = try await phone.history(search: "").map(\.text)
        XCTAssertEqual(clips, ["Can you send me the price list?"])
    }

    // MARK: Leaving / removal × in-flight sync

    func testChangesQueuedOfflineDoNotReachTheGroupAfterLeaving() async throws {
        // Case: the iPhone is off Wi-Fi, adds a note (waiting), leaves the group, then Wi-Fi returns.
        // Expected: the note never reaches the Mac, and the Mac lists only itself.
        let (mac, phone) = pair()
        await phone.setNetworkAllowed(false)
        let id = try await phone.createText(title: nil, body: "Written offline", kind: .text, collectionId: nil)
        let waiting = try await phone.favorite(id: id).summary.delivery
        XCTAssertEqual(waiting, .waiting)
        try await phone.leaveGroup()
        await phone.setNetworkAllowed(true)
        await phone.syncNow()
        let reached = await eventually(timeout: 0.3) { (try? await mac.favorite(id: id)) != nil }
        XCTAssertFalse(reached)
        let members = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(members, ["MacBook"])
    }

    func testARemovedDeviceInvitedBackGetsWhatChangedMeanwhile() async throws {
        // Case: the Mac removes the iPhone, adds a note and deletes a favorite; the iPhone joins again
        // with the Mac's invite code.
        // Expected: while removed nothing arrives; after joining the note is there and the deleted
        // favorite is in Recently Deleted (not live).
        let (mac, phone) = pair(phoneSeeded: false)
        let before = try await mac.favorites(FavoriteQuery()).count
        XCTAssertEqual(before, 8)
        try await mac.removeMember(deviceId: phone.deviceId)
        let id = try await mac.createText(title: nil, body: "Made while you were out", kind: .text, collectionId: nil)
        try await mac.delete(ids: [seedId(2)])
        let early = await eventually(timeout: 0.3) { (try? await phone.favorite(id: id)) != nil }
        XCTAssertFalse(early)
        try await phone.joinWithInvite(endpoint: macEndpoint, code: "K7Q2-M9XD", name: nil)
        let note = try await phone.favorite(id: id).summary.title
        XCTAssertEqual(note, "Made while you were out")
        let trash = try await phone.trash().map(\.id)
        XCTAssertEqual(trash, [seedId(2)])
    }

    func testLeavingWhileAnInvitationIsOnScreenStillLetsItBeAccepted() async throws {
        // Case: an iPhone in a group has a nearby invitation on screen, leaves its group, then accepts.
        // Expected: leaving does not withdraw the invitation; accepting puts it in a group again.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        phone.simulateIncomingInvite()
        try await phone.leaveGroup()
        let pending = await phone.pendingInvite()
        let inv = try XCTUnwrap(pending)
        try await phone.answerInvite(id: inv.id, accept: true, name: nil)
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
    }

    func testLeavingDuringAnOutgoingInvitationStillEndsWithItsAnswer() async throws {
        // Case: a Mac in a group sends a nearby invitation and leaves before the answer.
        // Expected: the answer still arrives (joined); the Mac then has a group made by the invite
        // (automatic password, nothing to show).
        let mac = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        mac.demoInviteDelay = .milliseconds(50)
        let log = EventLog(mac)
        let out = try await mac.invite(nearbyId: "demo-iphone", mine: false)
        try await mac.leaveGroup()
        let answered = await eventually { log.events.contains(.inviteAnswered(id: out.id, outcome: .joined, name: "Anna's iPhone 17")) }
        XCTAssertTrue(answered)
        let g = try await mac.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertTrue(g.autoPassword)
        let pw = try await mac.revealPassword()
        XCTAssertNil(pw)
    }

    // MARK: Network gate × invites × discovery

    func testInvitesAndDiscoveryFollowTheSameNetworkGate() async throws {
        // Case: per row: the gate inputs (Wi-Fi, sync paused, removed, phone in background) for a
        // Mac and an iPhone, then sending a nearby invitation and asking for the advertisement.
        // Expected: the invitation is sent exactly when the device advertises (the core's gate);
        // otherwise CoreError.networkNotAllowed and no advertisement. A Mac ignores background.
        let table: [(label: String, kind: DeviceKind, wifi: Bool, paused: Bool, removed: Bool, foreground: Bool, open: Bool)] = [
            ("mac, all clear", .mac, true, false, false, true, true),
            ("mac, background", .mac, true, false, false, false, true),
            ("mac, off Wi-Fi", .mac, false, false, false, true, false),
            ("mac, paused", .mac, true, true, false, true, false),
            ("mac, removed", .mac, true, false, true, true, false),
            ("phone, foreground", .iphone, true, false, false, true, true),
            ("phone, background", .iphone, true, false, false, false, false),
            ("phone, off Wi-Fi", .iphone, false, false, false, true, false),
            ("phone, paused", .iphone, true, true, false, true, false),
            ("phone, removed, foreground", .iphone, true, false, true, true, false),
        ]
        for row in table {
            let core = MockCore(deviceName: "D", kind: row.kind, seed: false)
            core.demoInviteDelay = .seconds(60)
            if row.removed {
                let other = MockCore(deviceName: "O", kind: .mac, seed: false)
                MockCore.link(other, core)
                try await other.removeMember(deviceId: core.deviceId)
            }
            await core.setNetworkAllowed(row.wifi)
            if row.paused { try await core.updateSettings(Settings(syncPaused: true)) }
            await core.setForeground(row.foreground)
            let advertised = await core.discoveryInfo() != nil
            XCTAssertEqual(advertised, row.open, row.label)
            if row.open {
                let out = try await core.invite(nearbyId: "demo-iphone", mine: false)
                XCTAssertEqual(out.number, 47, row.label)
                await core.cancelInvite(id: out.id)
            } else {
                await assertThrows(.networkNotAllowed, row.label) { try await core.invite(nearbyId: "demo-iphone", mine: false) }
            }
        }
    }

    // MARK: Device and person names × invites × device lists

    func testDeviceNamesAreCutLikeTheCoreAndListedThatWayOnTheOtherDevice() async throws {
        // Case: per row: the iPhone renames itself to a long or composed name; the Mac lists it.
        // Expected: at most 64 characters and 128 UTF-8 bytes, cut at a character; emoji joiners
        // (U+200D, a format character) are kept; the Mac shows exactly the stored name.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"   // 👨‍👩‍👧 (18 bytes, 5 scalars)
        let table: [(label: String, input: String, expected: String)] = [
            ("70 ASCII → 64", String(repeating: "a", count: 70), String(repeating: "a", count: 64)),
            ("64 CJK → 42 (126 bytes)", String(repeating: "文", count: 64), String(repeating: "文", count: 42)),
            ("43 CJK → 42", String(repeating: "文", count: 43), String(repeating: "文", count: 42)),
            ("42 CJK kept", String(repeating: "文", count: 42), String(repeating: "文", count: 42)),
            ("40 emoji → 32 (128 bytes)", String(repeating: "😀", count: 40), String(repeating: "😀", count: 32)),
            ("family emoji kept whole", "\(family) Mac", "\(family) Mac"),
            ("characters first, then bytes", String(repeating: "a", count: 63) + "文文", String(repeating: "a", count: 63) + "文"),
            ("cut lands on a space, trimmed", String(repeating: "文", count: 42) + "  x", String(repeating: "文", count: 42)),
        ]
        for row in table {
            let (mac, phone) = pair(phoneSeeded: false)
            try await phone.renameThisDevice(row.input)
            XCTAssertEqual(phone.deviceName, row.expected, row.label)
            XCTAssertLessThanOrEqual(phone.deviceName.utf8.count, 128, row.label)
            let listed = try await mac.groupState().members.map(\.name)
            XCTAssertEqual(listed, ["MacBook", row.expected], row.label)
        }
    }

    func testPersonNamesFromEveryPathAreCleanedTheSameWay() async throws {
        // Case: the same 64-character CJK name given through setPersonName, a password join as a new
        // person, an invite-code join and accepting a nearby invitation.
        // Expected: each stores the core-cleaned name (42 CJK characters).
        let long = String(repeating: "文", count: 64), expected = String(repeating: "文", count: 42)
        let a = MockCore(deviceName: "A", kind: .mac, seed: false)
        try await a.setPersonName(long)
        let viaSet = try await a.groupState().myPersonName
        XCTAssertEqual(viaSet, expected, "setPersonName")

        let (_, b) = pair(phoneSeeded: false, phoneInGroup: false)
        try await b.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: long))
        let viaJoin = try await b.groupState().myPersonName
        XCTAssertEqual(viaJoin, expected, "password join")

        let (_, c) = pair(phoneSeeded: false, phoneInGroup: false)
        try await c.joinWithInvite(endpoint: macEndpoint, code: "K7Q2-M9XD", name: long)
        let viaCode = try await c.groupState().myPersonName
        XCTAssertEqual(viaCode, expected, "invite code")

        let d = MockCore(deviceName: "D", kind: .iphone, seed: false, hasGroup: false)
        d.simulateIncomingInvite()
        let pending = await d.pendingInvite()
        try await d.answerInvite(id: try XCTUnwrap(pending).id, accept: true, name: long)
        let viaNearby = try await d.groupState().myPersonName
        XCTAssertEqual(viaNearby, expected, "nearby invite")
    }

    func testPersonNameNeedsMembershipAndAVisibleName() async throws {
        // Case: setPersonName without a group, on a removed device, and in a group with names
        // that have nothing visible ("", "   ", "\n\t", control characters only), also without a group.
        // Expected: (like the core, which checks the name first) CoreError.invalid("name not
        // accepted") for every invisible name, even without a group; otherwise noGroup / notMember;
        // the person name stays "Wen".
        let lone = MockCore(deviceName: "L", kind: .mac, seed: false, hasGroup: false)
        await assertThrows(.noGroup) { try await lone.setPersonName("Wen") }
        await assertThrows(.invalid("name not accepted")) { try await lone.setPersonName(" ") }
        let (mac, phone) = pair(phoneSeeded: false)
        try await mac.removeMember(deviceId: phone.deviceId)
        await assertThrows(.notMember) { try await phone.setPersonName("Wen") }
        try await mac.setPersonName("Wen")
        for blank in ["", "   ", "\n\t", "\u{0001}\u{0007}"] {
            await assertThrows(.invalid("name not accepted"), blank.debugDescription) { try await mac.setPersonName(blank) }
        }
        let kept = try await mac.groupState().myPersonName
        XCTAssertEqual(kept, "Wen")
    }

    // MARK: "Add my device" invite × Only me × leaving × subscription gate

    func testMyDeviceInviteAfterLeavingStartsFreshAsTheInvitersDevice() async throws {
        // Case: an iPhone in a group as "Anna" leaves, then accepts an "Add my device" invitation from
        // "Wen's Mac" (person "Wen"), typing "Anna" again.
        // Expected: in a group again as Wen's device (person "Wen"); the library it had stays.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        try await phone.setPersonName("Anna")
        try await phone.leaveGroup()
        phone.simulateIncomingInvite(mine: true)
        let pending = await phone.pendingInvite()
        let inv = try XCTUnwrap(pending)
        try await phone.answerInvite(id: inv.id, accept: true, name: "Anna")
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertEqual(g.myPersonName, "Wen")
        let count = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 8)
    }

    func testMyDeviceThenSharedGroupInvitationSwitchesPerson() async throws {
        // Case: accept "Add my device" from Wen, then a shared-group invitation from "Studio iMac"
        // (person "Lee") as "Anna".
        // Expected: first person "Wen"; after the second, "Anna" (one group at a time; the new person
        // names itself).
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false, hasGroup: false)
        phone.simulateIncomingInvite(mine: true)
        let a = await phone.pendingInvite()
        try await phone.answerInvite(id: try XCTUnwrap(a).id, accept: true, name: nil)
        let first = try await phone.groupState().myPersonName
        XCTAssertEqual(first, "Wen")
        phone.simulateIncomingInvite(from: "Studio iMac", person: "Lee")
        let b = await phone.pendingInvite()
        try await phone.answerInvite(id: try XCTUnwrap(b).id, accept: true, name: "Anna")
        let second = try await phone.groupState().myPersonName
        XCTAssertEqual(second, "Anna")
    }

    func testOnlyMeFavoritesReachADeviceAddedAsMine() async throws {
        // Case: the Mac has an "Only me" collection (Sales kit, not Team) and a Team collection; an
        // iPhone joins with the Mac's "Add my device" invite code.
        // Expected: as one of my devices it gets everything: the Only me favorites (Sales kit's 4)
        // and the Team collection; collections keep their Team flag.
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        try await mac.setCollectionTeam(id: SeedCollection.replies, team: true)
        _ = try await mac.newInvite(myDevice: true)
        try await phone.joinWithInvite(endpoint: macEndpoint, code: "K7Q2-M9XD", name: "ignored")
        let sales = try await phone.favorites(FavoriteQuery(collectionId: SeedCollection.sales)).count
        XCTAssertEqual(sales, 4)
        let colls = try await phone.collections()
        XCTAssertEqual(colls.first { $0.id == SeedCollection.sales }?.team, false)
        XCTAssertEqual(colls.first { $0.id == SeedCollection.replies }?.team, true)
        let person = try await phone.groupState().myPersonName
        XCTAssertNil(person, "an Add-my-device join never names a new person")
    }

    func testMyDeviceInviteNeedsTheSameGateAsAnyInvite() async throws {
        // Case: a phone in the background or with sync paused (what a lapsed subscription does
        // through the coordinator is covered in LocalPocketPlatform) sends a "mine" invitation.
        // Expected: networkNotAllowed in both; back in the foreground and resumed it is sent.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        phone.demoInviteDelay = .seconds(60)
        await phone.setForeground(false)
        await assertThrows(.networkNotAllowed) { try await phone.invite(nearbyId: "demo-mac", mine: true) }
        await phone.setForeground(true)
        try await phone.updateSettings(Settings(syncPaused: true))
        await assertThrows(.networkNotAllowed) { try await phone.invite(nearbyId: "demo-mac", mine: true) }
        try await phone.updateSettings(Settings())
        let out = try await phone.invite(nearbyId: "demo-mac", mine: true)
        XCTAssertEqual(out.number, 47)
        await phone.cancelInvite(id: out.id)
    }

    func testABlankPasswordJoinNameKeepsTheEarlierName() async throws {
        // Case: a device that had person name "Old" (then left) joins again as a new person with a
        // blank name, then with nil.
        // Expected: a blank or missing name does not rename the person; leaving cleared "Old", so nil.
        let (_, phone) = pair(phoneSeeded: false)
        try await phone.setPersonName("Old")
        try await phone.leaveGroup()
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: "  "))
        let name = try await phone.groupState().myPersonName
        XCTAssertNil(name)
    }

    // MARK: Invite code × nearby invite × password join

    func testAnInviteCodeJoinAfterAPasswordJoinKeepsNoPassword() async throws {
        // Case: an iPhone joins with the password (it can show it), leaves, and joins again with the
        // invite code.
        // Expected: after the password join the password is shown; after the code join nothing is.
        let (_, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: nil))
        let shown = try await phone.revealPassword()
        XCTAssertEqual(shown, "harbor-maple-71")
        try await phone.leaveGroup()
        try await phone.joinWithInvite(endpoint: macEndpoint, code: "K7Q2-M9XD", name: nil)
        let after = try await phone.revealPassword()
        XCTAssertNil(after)
    }
}
