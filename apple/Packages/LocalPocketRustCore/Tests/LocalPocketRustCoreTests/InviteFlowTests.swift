import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// Build 5's flows between real `RustCore`s on loopback: nearby invites as my device or as a new
/// person, Only me vs Team collections, clipboard sharing between my own devices, QR invites,
/// leaving, rejoining and removing a person — and how they combine.
final class InviteFlowTests: RustCoreTestCase {
    struct Device {
        let core: RustCore
        let events: EventRecorder
    }

    func device(_ name: String, kind: DeviceKind = .mac) async throws -> Device {
        let core = try makeCore(name, kind: kind)
        await core.setNetworkAllowed(true)
        if kind == .iphone || kind == .ipad { await core.setForeground(true) }
        return Device(core: core, events: EventRecorder(core))
    }

    /// What Bonjour would report for `core` right now.
    func endpoint(_ core: RustCore) async throws -> PeerEndpoint {
        var info = await core.discoveryInfo()
        if info == nil {
            await eventually("\(core.deviceName) advertises") { await core.discoveryInfo() != nil }
            info = await core.discoveryInfo()
        }
        let i = try unwrap(info, "\(core.deviceName) advertises")
        return PeerEndpoint(host: "127.0.0.1", port: i.port, name: i.txt["n"] ?? "", kind: DeviceKind(rawValue: i.txt["k"] ?? "") ?? .other,
                            shortCode: i.txt["c"], groupTag: i.txt["g"], instanceName: i.instanceName, acceptsInvites: i.txt["i"] == "1",
                            sharedTag: i.txt["s"])
    }

    /// Gives every device the current adverts of all the others (a Bonjour refresh).
    func browse(_ all: [Device]) async throws {
        var eps: [String: PeerEndpoint] = [:]
        for d in all { eps[d.core.deviceId] = try await endpoint(d.core) }
        for d in all { await d.core.peersChanged(all.filter { $0.core !== d.core }.compactMap { eps[$0.core.deviceId] }) }
    }

    /// `from` invites `to` (nearby, the number shown on both), `to` accepts with `name`; waits for
    /// "joined" on `from` and returns the invitation `to` saw.
    @discardableResult
    func invite(_ from: Device, _ to: Device, mine: Bool, name: String?, file: StaticString = #filePath, line: UInt = #line) async throws -> IncomingInvite {
        try await browse([from, to])
        let target = try unwrap(try await endpoint(to.core).instanceName, "instance name")
        let listed = await from.core.nearbyDevices()
        XCTAssertTrue(listed.contains { $0.id == target }, "\(to.core.deviceName) is nearby: \(listed)", file: file, line: line)
        let out = try await from.core.invite(nearbyId: target, mine: mine)
        let seen = await to.events.wait("invitation on \(to.core.deviceName)", file: file, line: line) {
            if case .inviteReceived(let i) = $0 { return i.number == out.number && !i.fromName.isEmpty }
            return false
        }
        guard case .inviteReceived(let shown)? = seen else { throw Unwrapped(description: "no invitation") }
        let pending = try unwrap(await to.core.pendingInvite(), "pending invitation")
        XCTAssertEqual(pending, shown, file: file, line: line)
        XCTAssertEqual(pending.numberText, out.numberText, file: file, line: line)
        try await to.core.answerInvite(id: pending.id, accept: true, name: name)
        await from.events.wait("\(to.core.deviceName) joined", file: file, line: line) {
            if case .inviteAnswered(let id, let o, _) = $0 { return id == out.id && o == .joined }
            return false
        }
        return pending
    }

    /// Waits until `a` and `b` are connected to each other (refreshing Bonjour on the way).
    func connected(_ a: Device, _ b: Device, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await browse([a, b])
        await eventually("\(a.core.deviceName) ↔ \(b.core.deviceName)", timeout: 10, file: file, line: line) {
            let ga = try await a.core.groupState(), gb = try await b.core.groupState()
            return ga.members.contains { $0.id == b.core.deviceId && $0.online } && gb.members.contains { $0.id == a.core.deviceId && $0.online }
        }
    }

    func texts(_ d: Device) async throws -> [String] {
        try await d.core.history(search: "").map(\.text)
    }

    /// A Team note made on `on` that `reaches` must receive: a barrier proving a sync round
    /// after everything made before it has run between the two.
    func barrier(_ on: Device, reaches: Device, collection: String?, file: StaticString = #filePath, line: UInt = #line) async throws {
        let id = try await on.core.createText(title: "Barrier", body: "barrier \(UUID().uuidString)", kind: .text, collectionId: collection)
        on.core.node.syncNow()
        await eventually("barrier on \(reaches.core.deviceName)", timeout: 10, file: file, line: line) {
            (try? await reaches.core.favorite(id: id)) != nil
        }
    }

    // MARK: Invite as my device

    func testInviteAsMyDeviceGetsOnlyMeFavoritesAndMyClipboard() async throws {
        // Case: my Mac (no group) has an Only me note; it invites my MacBook as "my device"; then copies
        // a text and an image (with a preview); then the MacBook taps the image anyway.
        // Expected: the invitation says mine, from "Wen's Mac"; afterwards both are in one auto-password
        // group, one person (not a team, same person id), no password to reveal on the MacBook; the
        // Only me note arrives; the text arrives in History from "Wen's Mac" as text; the image arrives as
        // a received file with the preview and downloads by itself, no tap (requested and downloaded,
        // kept 30 min from the download, so at least 30 min after the copy); its content is the same
        // bytes; the later tap changes nothing (still downloaded, same expiry).
        let mac = try await device("Wen's Mac"), book = try await device("Wen's MacBook")
        let note = try await mac.core.createText(title: "Only me", body: "private note", kind: .text, collectionId: nil)
        let inv = try await invite(mac, book, mine: true, name: nil)
        XCTAssertTrue(inv.mine)
        XCTAssertEqual(inv.fromName, "Wen's Mac")
        XCTAssertEqual(inv.fromKind, .mac)
        let gm = try await mac.core.groupState(), gb = try await book.core.groupState()
        XCTAssertTrue(gm.hasGroup && gb.hasGroup)
        XCTAssertTrue(gm.autoPassword && gb.autoPassword)
        XCTAssertFalse(gm.isTeam || gb.isTeam)
        XCTAssertEqual(gb.myPersonId, gm.myPersonId)
        XCTAssertEqual(Set(gb.members.map(\.name)), ["Wen's Mac", "Wen's MacBook"])
        let reveal = try await book.core.revealPassword()
        XCTAssertNil(reveal)
        try await connected(mac, book)
        await eventually("Only me note on my MacBook", timeout: 10) { (try? await book.core.favorite(id: note))?.body == "private note" }

        let text = "copied on my Mac \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(text), sourceApp: nil))
        mac.core.node.syncNow()
        await eventually("text clip on my MacBook", timeout: 10) { try await self.texts(book).contains(text) }
        let tc = try unwrap(try await book.core.history(search: text).first)
        XCTAssertEqual(tc.fromDevice, "Wen's Mac")
        XCTAssertNil(tc.receivedFile)
        let tv = try await book.core.clipContent(id: tc.id)
        XCTAssertEqual(tv, .text(text))

        let png = try XCTUnwrap(LocalTests.png(width: 16, height: 8))
        let imgId = try unwrap(try await mac.core.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil)))
        let preview = Data([0xFF, 0xD8]) + Data(repeating: 3, count: 500) + Data([0xFF, 0xD9])
        try await mac.core.setClipThumbnail(id: imgId, jpeg: preview)
        mac.core.node.syncNow()
        await eventually("image clip on my MacBook", timeout: 10) { try await book.core.history(search: "").contains { $0.kind == .image } }
        let ic = try unwrap(try await book.core.history(search: "").first { $0.kind == .image })
        XCTAssertEqual(ic.fromDevice, "Wen's Mac")
        XCTAssertNotNil(ic.receivedFile, "received file")
        await eventually("preview on my MacBook") { await book.core.clipThumbnail(id: ic.id) == preview }
        await eventually("image downloaded by itself", timeout: 10) {
            try await book.core.history(search: "").first { $0.id == ic.id }?.receivedFile?.downloaded == true
        }
        let done = try unwrap(try await book.core.history(search: "").first { $0.id == ic.id }?.receivedFile)
        XCTAssertTrue(done.requested)
        XCTAssertTrue(done.downloaded)
        XCTAssertGreaterThanOrEqual(done.expiresAt.timeIntervalSince(ic.copiedAt), 30 * 60 - 1)
        XCTAssertEqual(done.expiresAt.timeIntervalSinceNow, 30 * 60, accuracy: 15)
        guard case .file(let url) = try await book.core.clipContent(id: ic.id) else { return XCTFail("no file after download") }
        XCTAssertEqual(try Data(contentsOf: url), png)
        try await book.core.downloadClip(id: ic.id)
        let after = try unwrap(try await book.core.history(search: "").first { $0.id == ic.id }?.receivedFile)
        XCTAssertEqual(after, done)
    }

    // MARK: Invite as a new person

    func testInviteAsNewPersonSeesOnlyTeamCollectionsAndNoClipboard() async throws {
        // Case: my Mac has an Only me note and a Team collection "Family" with a note; it invites Anna's
        // iPad as a new person (name "Anna"); then copies a text and adds a second Family note.
        // Expected: the invitation is not mine; Anna's iPad is in a team (isTeam), person "Anna", a
        // different person id; it gets both Family notes but never the Only me note and never the clip.
        let mac = try await device("Wen's Mac"), ipad = try await device("Anna's iPad", kind: .ipad)
        let privateNote = try await mac.core.createText(title: "Only me", body: "just mine", kind: .text, collectionId: nil)
        let family = try await mac.core.createCollection(name: "Family", parentId: nil)
        try await mac.core.setCollectionTeam(id: family, team: true)
        let shared = try await mac.core.createText(title: "Groceries", body: "milk", kind: .text, collectionId: family)
        let inv = try await invite(mac, ipad, mine: false, name: "Anna")
        XCTAssertFalse(inv.mine)
        let gi = try await ipad.core.groupState(), gm = try await mac.core.groupState()
        XCTAssertTrue(gi.isTeam)
        XCTAssertTrue(gm.isTeam)
        XCTAssertEqual(gi.myPersonName, "Anna")
        XCTAssertNotEqual(gi.myPersonId, gm.myPersonId)
        try await connected(mac, ipad)
        // The person's name is a signed membership entry that reaches the inviter with the next sync.
        await eventually("my Mac sees the name Anna") {
            try await mac.core.groupState().members.first { $0.id == ipad.core.deviceId }?.personName == "Anna"
        }
        await eventually("Family note on Anna's iPad", timeout: 10) { (try? await ipad.core.favorite(id: shared))?.body == "milk" }
        let clip = "Mac clipboard \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(clip), sourceApp: nil))
        try await barrier(mac, reaches: ipad, collection: family)
        let leaked = try await texts(ipad)
        XCTAssertFalse(leaked.contains(clip), "\(leaked)")
        let p = await caught { _ = try await ipad.core.favorite(id: privateNote) }
        XCTAssertEqual(p, .notFound, "Only me note stays on my devices")
    }

    func testDeclinedInvitationChangesNothing() async throws {
        // Case: my Mac (no group) invites Anna's Mac, which declines.
        // Expected: the Mac hears .declined (and nothing else changes): neither device is in a group and
        // Anna's Mac has no pending invitation.
        let mac = try await device("Wen's Mac"), anna = try await device("Anna's Mac")
        try await browse([mac, anna])
        let target = try unwrap(try await endpoint(anna.core).instanceName)
        let out = try await mac.core.invite(nearbyId: target, mine: false)
        await anna.events.wait("invitation") { if case .inviteReceived = $0 { return true }; return false }
        let pending = try unwrap(await anna.core.pendingInvite())
        try await anna.core.answerInvite(id: pending.id, accept: false, name: nil)
        await mac.events.wait("declined") {
            if case .inviteAnswered(let id, .declined, _) = $0 { return id == out.id }
            return false
        }
        let gm = try await mac.core.groupState(), ga = try await anna.core.groupState()
        XCTAssertFalse(gm.hasGroup)
        XCTAssertFalse(ga.hasGroup)
        let after = await anna.core.pendingInvite()
        XCTAssertNil(after)
    }

    func testWithdrawnInvitationClosesOnTheOtherDevice() async throws {
        // Case: my Mac invites Anna's Mac and withdraws it before she answers; she then taps Join.
        // Expected: Anna's Mac gets inviteClosed for it and has no pending invitation; answering throws
        // "The invitation is no longer open. Ask them to invite you again."; nobody is in a group.
        let mac = try await device("Wen's Mac"), anna = try await device("Anna's Mac")
        try await browse([mac, anna])
        let out = try await mac.core.invite(nearbyId: try unwrap(try await endpoint(anna.core).instanceName), mine: true)
        await anna.events.wait("invitation") { if case .inviteReceived = $0 { return true }; return false }
        let pending = try unwrap(await anna.core.pendingInvite())
        await mac.core.cancelInvite(id: out.id)
        await anna.events.wait("closed") { $0 == .inviteClosed(id: pending.id) }
        let none = await anna.core.pendingInvite()
        XCTAssertNil(none)
        let e = await caught { try await anna.core.answerInvite(id: pending.id, accept: true, name: nil) }
        XCTAssertEqual(e, .other("The invitation is no longer open. Ask them to invite you again."))
        let gm = try await mac.core.groupState(), ga = try await anna.core.groupState()
        XCTAssertFalse(gm.hasGroup || ga.hasGroup)
    }

    // MARK: Clipboard × Teams

    func testClipReachesMyOtherDeviceButNotATeammateInvitedAMomentAgo() async throws {
        // Case: my Mac invites my iPhone as my device, then Anna's Mac as a new person; my Mac copies a
        // text right after; a Team note follows as a barrier.
        // Expected: the text reaches my iPhone (from "Wen's Mac") but never Anna's Mac, which did get the
        // Team note made after the copy; Anna's device list shows two people.
        let mac = try await device("Wen's Mac"), phone = try await device("Wen's iPhone", kind: .iphone)
        let anna = try await device("Anna's Mac")
        try await invite(mac, phone, mine: true, name: nil)
        let family = try await mac.core.createCollection(name: "Family", parentId: nil)
        try await mac.core.setCollectionTeam(id: family, team: true)
        try await invite(mac, anna, mine: false, name: "Anna")
        try await browse([mac, phone, anna])
        try await connected(mac, phone)
        try await connected(mac, anna)
        let text = "for my phone only \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(text), sourceApp: nil))
        mac.core.node.syncNow()
        await eventually("text on my iPhone", timeout: 10) { try await self.texts(phone).contains(text) }
        let onPhone = try unwrap(try await phone.core.history(search: text).first)
        XCTAssertEqual(onPhone.fromDevice, "Wen's Mac")
        try await barrier(mac, reaches: anna, collection: family)
        let annaTexts = try await texts(anna)
        XCTAssertFalse(annaTexts.contains(text), "\(annaTexts)")
        let people = try await anna.core.groupState().people
        XCTAssertEqual(people.count, 2)
    }

    func testClipboardSyncOffKeepsClipsOnThisDevice() async throws {
        // Case: my Mac and my MacBook (my devices); the MacBook turns clipboard sharing off; the Mac copies
        // a text, then a note follows as a barrier; then the Mac turns it off and copies another.
        // Expected: the first text never shows on the MacBook (it drops offers); the second stays on the Mac.
        let mac = try await device("Wen's Mac"), book = try await device("Wen's MacBook")
        try await invite(mac, book, mine: true, name: nil)
        try await connected(mac, book)
        var sb = await book.core.settings()
        sb.clipboardSync = false
        try await book.core.updateSettings(sb)
        let first = "first \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(first), sourceApp: nil))
        try await barrier(mac, reaches: book, collection: nil)
        var sm = await mac.core.settings()
        sm.clipboardSync = false
        try await mac.core.updateSettings(sm)
        sb.clipboardSync = true
        try await book.core.updateSettings(sb)
        let second = "second \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(second), sourceApp: nil))
        try await barrier(mac, reaches: book, collection: nil)
        let got = try await texts(book)
        XCTAssertFalse(got.contains(first), "\(got)")
        XCTAssertFalse(got.contains(second), "\(got)")
    }

    // MARK: Leaving and rejoining

    func testLeaveThenRejoinAsANewPerson() async throws {
        // Case: my MacBook joined my Mac as my device; it leaves; the Mac copies a text; then the Mac
        // invites it again, this time as a new person ("Lin"), and copies another text.
        // Expected: after leaving the MacBook has no group (not "removed"), its library is kept, the Mac
        // no longer lists it, leaving again is .noGroup; it is nearby again and joins (outcome joined) as a
        // teammate (isTeam, person "Lin", other person id); neither text ever reaches it.
        let mac = try await device("Wen's Mac"), book = try await device("Wen's MacBook")
        try await invite(mac, book, mine: true, name: nil)
        try await connected(mac, book)
        let note = try await mac.core.createText(title: "Mine", body: "shared with my MacBook", kind: .text, collectionId: nil)
        await eventually("note on the MacBook", timeout: 10) { (try? await book.core.favorite(id: note)) != nil }

        try await book.core.leaveGroup()
        let gb = try await book.core.groupState()
        XCTAssertFalse(gb.hasGroup)
        XCTAssertFalse(gb.removedFromGroup)
        let kept = try await book.core.favorite(id: note).body
        XCTAssertEqual(kept, "shared with my MacBook")
        await eventually("the Mac drops it", timeout: 10) {
            !(try await mac.core.groupState().members.contains { $0.id == book.core.deviceId })
        }
        let again = await caught { try await book.core.leaveGroup() }
        XCTAssertEqual(again, .noGroup)
        let afterLeave = "after leaving \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(afterLeave), sourceApp: nil))

        let inv = try await invite(mac, book, mine: false, name: "Lin")
        XCTAssertFalse(inv.mine)
        let gm = try await mac.core.groupState(), gb2 = try await book.core.groupState()
        XCTAssertTrue(gb2.hasGroup)
        XCTAssertTrue(gb2.isTeam)
        XCTAssertEqual(gb2.myPersonName, "Lin")
        XCTAssertNotEqual(gb2.myPersonId, gm.myPersonId)
        try await connected(mac, book)
        let family = try await mac.core.createCollection(name: "Family", parentId: nil)
        try await mac.core.setCollectionTeam(id: family, team: true)
        let afterRejoin = "after rejoining \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(afterRejoin), sourceApp: nil))
        try await barrier(mac, reaches: book, collection: family)
        let got = try await texts(book)
        XCTAssertFalse(got.contains(afterLeave), "\(got)")
        XCTAssertFalse(got.contains(afterRejoin), "\(got)")
    }

    func testRemovePersonTakesTheTeammateOut() async throws {
        // Case: my Mac invites Anna's Mac as a new person, then removes her person.
        // Expected (1.1): Anna's Mac learns it from the shared group's log and forgets that group: it gets
        // membersChanged (being removed from a shared group is not "this device was removed", which is about
        // My devices), ends with no group, not inShared and not removedFromGroup (she had no My devices), and
        // keeps the Team note; my Mac no longer lists her, and (only in the shared group itself, no My devices) has no
        // password to change: autoPassword, no password-change prompt; removing the same person again is .notFound.
        let mac = try await device("Wen's Mac"), anna = try await device("Anna's Mac")
        let family = try await mac.core.createCollection(name: "Family", parentId: nil)
        try await mac.core.setCollectionTeam(id: family, team: true)
        let shared = try await mac.core.createText(title: "Trip", body: "Lisbon", kind: .text, collectionId: family)
        try await invite(mac, anna, mine: false, name: "Anna")
        try await connected(mac, anna)
        await eventually("Team note on Anna's Mac", timeout: 10) { (try? await anna.core.favorite(id: shared)) != nil }
        let person = try unwrap(try await anna.core.groupState().myPersonId)
        let seen = anna.events.all.count
        try await mac.core.removePerson(personId: person)
        await eventually("Anna's Mac forgets the shared group", timeout: 10) { try await !anna.core.groupState().inShared }
        let ga = try await anna.core.groupState()
        let after = anna.events.all.dropFirst(seen)
        XCTAssertTrue(after.contains(.membersChanged), "\(after)")
        XCTAssertFalse(anna.events.all.contains(.removedFromGroup))
        XCTAssertFalse(ga.removedFromGroup)
        XCTAssertFalse(ga.hasGroup)
        XCTAssertFalse(ga.inShared)
        let keeps = try await anna.core.favorite(id: shared).body
        XCTAssertEqual(keeps, "Lisbon")
        let gm = try await mac.core.groupState()
        XCTAssertFalse(gm.members.contains { $0.id == anna.core.deviceId })
        XCTAssertTrue(gm.autoPassword)
        XCTAssertFalse(gm.passwordChangeRecommended)
        let twice = await caught { try await mac.core.removePerson(personId: person) }
        XCTAssertEqual(twice, .notFound)
    }

    func testATeammateWithoutDevicesOfHerOwnAddsOne() async throws {
        // Case (1.1): my Mac (no group) invites Anna's Mac nearby as a new person "Anna", so Anna's Mac is only in the
        // shared group; then Anna's Mac shows an "Add my device" code, twice.
        // Expected: the first newDeviceCode already returns a code "XXXX-XXXX" (My devices of one are made for her,
        // no error); Anna's Mac then has My devices and is still in the shared group (inShared, isTeam), her person
        // id and name "Anna" unchanged; the second code differs from the first.
        let mac = try await device("Wen's Mac"), anna = try await device("Anna's Mac")
        try await invite(mac, anna, mine: false, name: "Anna")
        let before = try await anna.core.groupState()
        let code1 = try await anna.core.newDeviceCode()
        XCTAssertNotNil(code1.range(of: "^[A-Z0-9]{4}-[A-Z0-9]{4}$", options: .regularExpression), code1)
        let g = try await anna.core.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertTrue(g.inShared)
        XCTAssertTrue(g.isTeam)
        XCTAssertEqual(g.myPersonId, before.myPersonId)
        XCTAssertEqual(g.myPersonName, "Anna")
        let code2 = try await anna.core.newDeviceCode()
        XCTAssertNotEqual(code1, code2)
    }

    func testMembersAreNotNearbyAndARemovedDeviceGetsNoClipsButIsNearbyAgain() async throws {
        // Case: my Mac invites my MacBook as my device; Bonjour still reports it; then the Mac removes it
        // (removeMember) and copies a text.
        // Expected: while a member the MacBook is not in the Mac's nearby list; once removed it gets
        // removedFromGroup, the text never reaches it (its History has no clip from the Mac), and it is
        // listed as nearby again (it can be invited back).
        let mac = try await device("Wen's Mac"), book = try await device("Wen's MacBook")
        try await invite(mac, book, mine: true, name: nil)
        try await connected(mac, book)
        let member = await mac.core.nearbyDevices()
        XCTAssertEqual(member, [], "a member is not offered for an invite")
        try await mac.core.removeMember(deviceId: book.core.deviceId)
        await book.events.wait("removed", timeout: 10) { $0 == .removedFromGroup }
        let text = "after removal \(UUID().uuidString)"
        _ = try await mac.core.recordClip(NewClip(content: .text(text), sourceApp: nil))
        mac.core.node.syncNow()
        try await browse([mac, book])
        let instance = try await endpoint(book.core).instanceName
        await eventually("nearby again") { await mac.core.nearbyDevices().contains { $0.id == instance } }
        let got = try await book.core.history(search: "")
        XCTAssertFalse(got.contains { $0.text == text }, "\(got.map(\.text))")
    }

    // MARK: QR invites × password groups

    func testQRInvitesIntoAPasswordGroupAsMyDeviceAndAsFamily() async throws {
        // Case: my Mac made a password group with an Only me note; my MacBook joins with a "my device" QR
        // code; Anna's Mac joins with a "family" QR code as "Anna"; then the used family code is tried again.
        // Expected: the MacBook is my device (same person, not auto-password) and gets the Only me note;
        // Anna's Mac is a new person named "Anna" in a team and does not; a used code is .wrongDeviceCode.
        let mac = try await device("Wen's Mac"), book = try await device("Wen's MacBook"), anna = try await device("Anna's Mac")
        try await mac.core.createGroup(password: "correct horse battery", personName: "Wen")
        let note = try await mac.core.createText(title: "Only me", body: "mine", kind: .text, collectionId: nil)
        let ep = try await endpoint(mac.core)
        let mine = try await mac.core.newInvite(myDevice: true)
        try await book.core.joinWithInvite(endpoint: ep, code: mine.code, name: "ignored for my device")
        let gb = try await book.core.groupState(), gm = try await mac.core.groupState()
        XCTAssertEqual(gb.myPersonId, gm.myPersonId)
        XCTAssertFalse(gb.autoPassword)
        XCTAssertFalse(gb.isTeam)
        let fam = try await mac.core.newInvite(myDevice: false)
        try await anna.core.joinWithInvite(endpoint: ep, code: fam.code, name: "Anna")
        let ga = try await anna.core.groupState()
        XCTAssertTrue(ga.isTeam)
        XCTAssertEqual(ga.myPersonName, "Anna")
        XCTAssertNotEqual(ga.myPersonId, gm.myPersonId)
        try await connected(mac, book)
        await eventually("Only me note on my MacBook", timeout: 10) { (try? await book.core.favorite(id: note)) != nil }
        try await connected(mac, anna)
        let family = try await mac.core.createCollection(name: "Family", parentId: nil)
        try await mac.core.setCollectionTeam(id: family, team: true)
        try await barrier(mac, reaches: anna, collection: family)
        let p = await caught { _ = try await anna.core.favorite(id: note) }
        XCTAssertEqual(p, .notFound)
        let c = try await device("Someone else")
        let reused = await caught { try await c.core.joinWithInvite(endpoint: ep, code: fam.code, name: nil) }
        XCTAssertEqual(reused, .wrongDeviceCode)
    }

    func testNearbyInviteFromAPasswordGroupKeepsThePassword() async throws {
        // Case: my Mac has a password group; it invites Anna's Mac nearby as a new person.
        // Expected: joined; my Mac's own group keeps its typed password (not autoPassword) and still reveals it;
        // (1.1) Anna's Mac is only in the shared group, with no My devices of its own, so it has no password to
        // show or change (autoPassword true) and reveals nil.
        let mac = try await device("Wen's Mac"), anna = try await device("Anna's Mac")
        try await mac.core.createGroup(password: "correct horse battery", personName: "Wen")
        let inv = try await invite(mac, anna, mine: false, name: "Anna")
        XCTAssertEqual(inv.personName, "Wen")
        let gm = try await mac.core.groupState(), ga = try await anna.core.groupState()
        XCTAssertFalse(gm.autoPassword)
        XCTAssertTrue(ga.autoPassword)
        XCTAssertTrue(ga.inShared)
        let pm = try await mac.core.revealPassword()
        XCTAssertEqual(pm, "correct horse battery")
        let pa = try await anna.core.revealPassword()
        XCTAssertNil(pa)
    }

    // MARK: Device names × invites

    func testCJKAndEmojiNamesAndThe128ByteCapAcrossAnInvite() async throws {
        // Case: "王芳的 Mac 🍎" invites a device whose name is 60 × "名" (180 bytes) as a new person "小明 🎈".
        // Expected: the invitation shows "王芳的 Mac 🍎"; the answer carries the joiner's name as the
        // inviter sees it in its device list: at most 128 UTF-8 bytes and a prefix of the original;
        // the person name "小明 🎈" arrives intact.
        let mac = try await device("王芳的 Mac 🍎")
        let longName = String(repeating: "名", count: 60)
        let other = try await device(longName)
        let inv = try await invite(mac, other, mine: false, name: "小明 🎈")
        XCTAssertEqual(inv.fromName, "王芳的 Mac 🍎")
        let answered = mac.events.all.compactMap { e -> String? in
            if case .inviteAnswered(_, .joined, let name) = e { return name }
            return nil
        }.first
        let seen = try unwrap(try await mac.core.groupState().members.first { $0.id == other.core.deviceId })
        XCTAssertLessThanOrEqual(seen.name.utf8.count, 128)
        XCTAssertTrue(longName.hasPrefix(seen.name), seen.name)
        XCTAssertGreaterThan(seen.name.count, 0)
        XCTAssertEqual(answered, seen.name)
        try await connected(mac, other)
        await eventually("person name on the inviter") {
            try await mac.core.groupState().members.first { $0.id == other.core.deviceId }?.personName == "小明 🎈"
        }
        let joinerSees = try await other.core.groupState().myPersonName
        XCTAssertEqual(joinerSees, "小明 🎈")
    }
}
