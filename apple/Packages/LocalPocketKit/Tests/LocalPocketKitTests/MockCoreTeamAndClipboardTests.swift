import XCTest
@testable import LocalPocketKit

/// MockCore's members added in release 1.0, checked against the Rust core's behaviour
/// (lp-node `leave_group`, `remove_person`, `new_invite`, `join_with_invite`; lp-store
/// `download_clip`, `set_clip_thumbnail`, `clip_thumbnail`, the clipboard settings).
final class MockCoreTeamAndClipboardTests: XCTestCase {
    private let macEndpoint = PeerEndpoint(host: "macbook.local", port: 47_600, name: "MacBook", kind: .mac, shortCode: "4F2K", groupTag: nil)

    /// A Mac in a group and an iPhone, linked, syncing after 20 ms.
    private func pair(phoneSeeded: Bool = true, phoneInGroup: Bool = true) -> (mac: MockCore, phone: MockCore) {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: phoneSeeded, hasGroup: phoneInGroup)
        mac.syncDelay = .milliseconds(20)
        phone.syncDelay = .milliseconds(20)
        MockCore.link(mac, phone)
        return (mac, phone)
    }

    // MARK: leaveGroup

    func testLeaveWithoutAGroupIsNoGroup() async throws {
        // Case: a device that never had a group calls leaveGroup().
        // Expected: CoreError.noGroup (like the core); no event; still no group.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: false)
        let log = EventLog(core)
        await assertThrows(.noGroup) { try await core.leaveGroup() }
        let events = await log.settled(atLeast: 0)
        XCTAssertEqual(events, [])
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
    }

    func testLeavingForgetsTheGroupAndKeepsTheLibrary() async throws {
        // Case: a linked iPhone (person name "Wen", knows the password) leaves.
        // Expected: on the iPhone: no group, not "removed", only itself listed, no person name, no
        // password to show, sync phase noGroup, the 8 favorites stay;
        // events membersChanged. On the Mac: only the Mac is listed, and it gets membersChanged.
        let (mac, phone) = pair()
        try await phone.setPersonName("Wen")
        let before = try await phone.favorites(FavoriteQuery()).count
        let phoneLog = EventLog(phone), macLog = EventLog(mac)
        try await phone.leaveGroup()
        let g = try await phone.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
        XCTAssertEqual(g.members.map(\.name), ["iPhone"])
        XCTAssertNil(g.myPersonName)
        let pw = try await phone.revealPassword()
        XCTAssertNil(pw)
        let phase = await phone.syncStatus().phase
        XCTAssertEqual(phase, .noGroup)
        let after = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(after, before)
        XCTAssertEqual(after, 8)
        let macMembers = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(macMembers, ["MacBook"])
        let pe = await phoneLog.settled(atLeast: 1)
        XCTAssertEqual(pe, [.membersChanged])
        let me = await macLog.settled(atLeast: 1)
        XCTAssertEqual(me, [.membersChanged])
    }

    func testAfterLeavingNothingSyncsEitherWay() async throws {
        // Case: the iPhone left; then each side adds a note and the Mac syncs now.
        // Expected: neither note reaches the other device (both stay "only here"), and the Mac has
        // nothing pending for the iPhone.
        let (mac, phone) = pair()
        try await phone.leaveGroup()
        let fromMac = try await mac.createText(title: nil, body: "Mac note", kind: .text, collectionId: nil)
        let fromPhone = try await phone.createText(title: nil, body: "Phone note", kind: .text, collectionId: nil)
        await mac.syncNow()
        await assertThrows(.notFound) { try await phone.favorite(id: fromMac) }
        await assertThrows(.notFound) { try await mac.favorite(id: fromPhone) }
        let macDelivery = try await mac.favorite(id: fromMac).summary.delivery
        XCTAssertEqual(macDelivery, .onlyHere)
        let pending = await mac.syncStatus().pendingChanges
        XCTAssertEqual(pending, 0)
    }

    func testLeavingTwiceIsNoGroupTheSecondTime() async throws {
        // Case: leaveGroup() twice.
        // Expected: the first succeeds; the second throws CoreError.noGroup.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        try await core.leaveGroup()
        await assertThrows(.noGroup) { try await core.leaveGroup() }
    }

    func testARemovedDeviceCanLeave() async throws {
        // Case: the Mac removes the iPhone; the iPhone then leaves.
        // Expected: before leaving it reports removedFromGroup; afterwards neither group nor
        // "removed" (it can start over), and it can create a new group.
        let (mac, phone) = pair()
        try await mac.removeMember(deviceId: phone.deviceId)
        let removed = try await phone.groupState().removedFromGroup
        XCTAssertTrue(removed)
        try await phone.leaveGroup()
        let g = try await phone.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
        try await phone.createGroup(password: "a-new-password-1")
        let again = try await phone.groupState().hasGroup
        XCTAssertTrue(again)
    }

    func testADeviceWithoutAGroupIsNotListedOrSyncedWith() async throws {
        // Case: a Mac in a group linked to an iPhone that has not joined yet (onboarding); the Mac
        // adds a note.
        // Expected: (like the core: only members are listed and synced with) the Mac lists only
        // itself, the note stays "only here" and does not reach the iPhone; after the iPhone joins,
        // the Mac lists both.
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        let before = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(before, ["MacBook"])
        let id = try await mac.createText(title: nil, body: "Before joining", kind: .text, collectionId: nil)
        await mac.syncNow()
        let delivery = try await mac.favorite(id: id).summary.delivery
        XCTAssertEqual(delivery, .onlyHere)
        await assertThrows(.notFound) { try await phone.favorite(id: id) }
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: nil))
        let after = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(after, ["MacBook", "iPhone"])
    }

    // MARK: removePerson

    func testRemovePerson() async throws {
        // Case: removePerson with this person's id ("" = the mock's person, or this device id),
        // the linked iPhone's device id, and an unknown id. (Every mock member is this person's device.)
        // Expected: this person → CoreError.invalid with the core's wording; anyone else →
        // CoreError.notFound; the iPhone stays a member and no event is sent.
        let (mac, phone) = pair()
        let log = EventLog(mac)
        let you = CoreError.invalid("that is you: remove your devices one by one or leave")
        let table: [(String, String, CoreError)] = [
            ("my person", "", you), ("this device", mac.deviceId, you),
            ("the iPhone", phone.deviceId, .notFound), ("unknown", "ffffffffffffffffffffffffffffffff", .notFound),
        ]
        for (label, id, expected) in table {
            await assertThrows(expected, label) { try await mac.removePerson(personId: id) }
        }
        let members = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(members, ["MacBook", "iPhone"])
        let events = await log.settled(atLeast: 0)
        XCTAssertEqual(events, [])
    }

    // MARK: newInvite

    func testNewInviteForBothKinds() async throws {
        // Case: newInvite(myDevice: true) and (myDevice: false) on a device in a group.
        // Expected: the demo code "K7Q2-M9XD" (fixed so UI tests can type it), the kind asked for,
        // port 47600, valid 10 minutes from now.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        for myDevice in [true, false] {
            let start = Date()
            let invite = try await core.newInvite(myDevice: myDevice)
            let end = Date()
            XCTAssertEqual(invite.code, "K7Q2-M9XD")
            XCTAssertEqual(invite.myDevice, myDevice)
            XCTAssertEqual(invite.port, 47_600)
            XCTAssertGreaterThanOrEqual(invite.expiresAt, start.addingTimeInterval(600))
            XCTAssertLessThanOrEqual(invite.expiresAt, end.addingTimeInterval(600))
            XCTAssertEqual(invite.url(host: "mac.local")?.absoluteString,
                           "faveshare://join?h=mac.local&p=47600&c=K7Q2-M9XD&k=\(myDevice ? "mine" : "family")")
        }
    }

    func testNewInviteWithoutAGroupIsNoGroup() async throws {
        // Case: newInvite on a device without a group, for both kinds.
        // Expected: CoreError.noGroup (like the core).
        let core = MockCore(deviceName: "Mac", kind: .mac, hasGroup: false)
        await assertThrows(.noGroup) { try await core.newInvite(myDevice: true) }
        await assertThrows(.noGroup) { try await core.newInvite(myDevice: false) }
    }

    // MARK: joinWithInvite

    func testJoinWithAWrongCodeChangesNothing() async throws {
        // Case: an iPhone without a group joins with codes that are not the Mac's
        // ("AAAA-BBBB", "", "K7Q2-M9X", "K7Q2-M9XDE").
        // Expected: CoreError.wrongDeviceCode each time; still no group; no favorites arrived.
        let (_, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        for code in ["AAAA-BBBB", "", "K7Q2-M9X", "K7Q2-M9XDE"] {
            await assertThrows(.wrongDeviceCode, code) { try await phone.joinWithInvite(endpoint: macEndpoint, code: code, name: "Wen") }
        }
        let g = try await phone.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertNil(g.myPersonName)
        let count = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 0)
    }

    func testJoinWithAFamilyInviteBringsTheWholeLibrary() async throws {
        // Case (TC42 with a QR invite): the Mac shows an "Invite family" code, deletes one favorite;
        // an empty iPhone joins with the code typed as "k7q2 m9xd" and the name "  Wen  ".
        // Expected: in the group as "Wen" (trimmed), no password to show (an invite never tells it);
        // the 7 favorites, the deleted item in Recently Deleted (not resurrected), the 4
        // collections; events membersChanged then libraryChanged; the Mac lists both devices.
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        _ = try await mac.newInvite(myDevice: false)
        try await mac.delete(ids: [seedId(8)])
        let log = EventLog(phone)
        try await phone.joinWithInvite(endpoint: macEndpoint, code: "k7q2 m9xd", name: "  Wen  ")
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
        XCTAssertEqual(g.myPersonName, "Wen")
        let pw = try await phone.revealPassword()
        XCTAssertNil(pw)
        let favorites = try await phone.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(Set(favorites), Set((1...7).map(seedId)))
        let trash = try await phone.trash().map(\.id)
        XCTAssertEqual(trash, [seedId(8)])
        let collections = try await phone.collections().map(\.name)
        XCTAssertEqual(collections, ["Product images", "Quick replies", "Sales kit", "Snippets"])
        let events = await log.settled(atLeast: 2)
        XCTAssertEqual(events, [.membersChanged, .libraryChanged])
        let members = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(members, ["MacBook", "iPhone"])
    }

    func testJoinWithAnInviteNamesOnlyANewPerson() async throws {
        // Case, per row: what the Mac showed last (nothing, "Invite family", "Add my device") × the
        // name given (a name, blank, nil).
        // Expected: the name (trimmed) is kept only for a new person (no invite shown or a family
        // invite) and only when it is not blank; "Add my device" makes the iPhone the Mac's device,
        // so its own name is ignored.
        let table: [(label: String, shown: Bool?, name: String?, expected: String?)] = [
            ("no invite shown, name", nil, "Ann", "Ann"),
            ("family, name", false, "Ann", "Ann"),
            ("family, blank", false, "   ", nil),
            ("family, nil", false, nil, nil),
            ("my device, name", true, "Ann", nil),
            ("my device, nil", true, nil, nil),
        ]
        for row in table {
            let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
            if let shown = row.shown { _ = try await mac.newInvite(myDevice: shown) }
            try await phone.joinWithInvite(endpoint: macEndpoint, code: "K7Q2-M9XD", name: row.name)
            let g = try await phone.groupState()
            XCTAssertTrue(g.hasGroup, row.label)
            XCTAssertEqual(g.myPersonName, row.expected, row.label)
        }
    }

    func testJoinWithAnInviteClearsRemoved() async throws {
        // Case: the Mac removed the iPhone; the iPhone joins again with the Mac's invite code.
        // Expected: a member again (hasGroup, not removed).
        let (mac, phone) = pair()
        try await mac.removeMember(deviceId: phone.deviceId)
        try await phone.joinWithInvite(endpoint: macEndpoint, code: "K7Q2-M9XD", name: nil)
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
    }

    // MARK: Clipboard between my devices

    func testDownloadClip() async throws {
        // Case: downloadClip for a clip in History and for an unknown id.
        // Expected: a known clip → historyChanged; unknown → CoreError.notFound and no event.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let clip = try await core.history(search: "")[0]
        var log = EventLog(core)
        try await core.downloadClip(id: clip.id)
        let events = await log.settled(atLeast: 1)
        XCTAssertEqual(events, [.historyChanged])
        log = EventLog(core)
        await assertThrows(.notFound) { try await core.downloadClip(id: "nope") }
        let none = await log.settled(atLeast: 0)
        XCTAssertEqual(none, [])
    }

    func testClipThumbnailSizeLimits() async throws {
        // Case: previews of 0, 1, 24 KB (24,576 bytes) and 24 KB + 1 bytes for a clip.
        // Expected: (the core's 24 KB limit) 0 and 24,577 bytes → CoreError.invalid("preview too
        // large") and the previous preview stays; 1 and 24,576 bytes are stored and read back.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let id = try await core.history(search: "")[2].id
        let table: [(label: String, bytes: Int, stored: Bool)] = [
            ("one byte", 1, true), ("empty", 0, false), ("24 KB", 24 * 1024, true), ("24 KB + 1", 24 * 1024 + 1, false),
        ]
        var current: Data?
        for row in table {
            let jpeg = Data(repeating: UInt8(row.bytes % 251), count: row.bytes)
            if row.stored {
                try await core.setClipThumbnail(id: id, jpeg: jpeg)
                current = jpeg
            } else {
                await assertThrows(.invalid("preview too large"), row.label) { try await core.setClipThumbnail(id: id, jpeg: jpeg) }
            }
            let read = await core.clipThumbnail(id: id)
            XCTAssertEqual(read, current, row.label)
        }
    }

    func testClipThumbnailFollowsTheClip() async throws {
        // Case: a preview set for an unknown id; previews of a clip that is then removed, and of one
        // whose history is then cleared; a preview replaced by a newer one.
        // Expected: an unknown id is accepted but nothing is stored (like the core's UPDATE of no
        // row); a removed or cleared clip has no preview; the newer preview replaces the older;
        // setting a preview sends historyChanged.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let clips = try await core.history(search: "")
        let a = clips[0].id, b = clips[1].id
        try await core.setClipThumbnail(id: "unknown", jpeg: Data([1]))
        let unknown = await core.clipThumbnail(id: "unknown")
        XCTAssertNil(unknown)
        let log = EventLog(core)
        try await core.setClipThumbnail(id: a, jpeg: Data([1, 2]))
        try await core.setClipThumbnail(id: a, jpeg: Data([3]))
        let events = await log.settled(atLeast: 2)
        XCTAssertEqual(events, [.historyChanged, .historyChanged])
        let replaced = await core.clipThumbnail(id: a)
        XCTAssertEqual(replaced, Data([3]))
        try await core.setClipThumbnail(id: b, jpeg: Data([4]))
        try await core.removeClips(ids: [a])
        let removed = await core.clipThumbnail(id: a)
        XCTAssertNil(removed)
        let kept = await core.clipThumbnail(id: b)
        XCTAssertEqual(kept, Data([4]))
        try await core.clearHistory()
        let cleared = await core.clipThumbnail(id: b)
        XCTAssertNil(cleared)
    }

    func testNoThumbnailByDefault() async throws {
        // Case: clipThumbnail for every seeded clip and for an unknown id.
        // Expected: nil for all.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        for c in try await core.history(search: "") {
            let t = await core.clipThumbnail(id: c.id)
            XCTAssertNil(t, c.text)
        }
        let none = await core.clipThumbnail(id: "x")
        XCTAssertNil(none)
    }

    func testSeededClipsAreAllMadeHere() async throws {
        // Case: the seeded History on a Mac and on an iPhone.
        // Expected: no clip came from another device (fromDevice and receivedFile nil).
        for core in [MockCore(deviceName: "Mac", kind: .mac), MockCore(deviceName: "iPhone", kind: .iphone)] {
            let clips = try await core.history(search: "")
            XCTAssertFalse(clips.isEmpty)
            for c in clips {
                XCTAssertNil(c.fromDevice, c.text)
                XCTAssertNil(c.receivedFile, c.text)
            }
        }
    }

    func testClipboardSettings() async throws {
        // Case: updateSettings with clipboard sharing off and each clip-file lifetime from below
        // to above the core's range (1 minute … 1 day).
        // Expected: clipboardSync is stored as given; minutes are clamped like the core:
        // Int.min, -5, 0 → 1; 1, 10, 30, 60, 1440 unchanged; 1441, Int.max → 1440. Other fields untouched.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let table: [(Int, Int)] = [(Int.min, 1), (-5, 1), (0, 1), (1, 1), (10, 10), (30, 30), (60, 60), (1440, 1440), (1441, 1440), (Int.max, 1440)]
        for (given, expected) in table {
            var s = Settings(historyRetentionDays: 7)
            s.clipboardSync = false
            s.clipFileMinutes = given
            try await core.updateSettings(s)
            let stored = await core.settings()
            XCTAssertEqual(stored.clipFileMinutes, expected, "\(given)")
            XCTAssertFalse(stored.clipboardSync, "\(given)")
            XCTAssertEqual(stored.historyRetentionDays, 7, "\(given)")
        }
    }
}
