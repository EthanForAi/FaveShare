import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// Build 5's bridge calls on one `RustCore` (no second device): nearby devices, invites and their
/// error wording, QR invites, leaving, removing a person, clipboard clips from other devices,
/// the new settings and the advertised model name.
final class InviteBridgeTests: RustCoreTestCase {
    let password = "correct horse battery"
    let missingClip = String(repeating: "0", count: 32)
    let couldNotReachNearby = "Couldn't reach that device. Make sure FaveShare is open on it and it is on the same Wi-Fi."
    let couldNotReachJoin = "Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it."
    let noLongerOpen = "The invitation is no longer open. Ask them to invite you again."

    /// A TCP port on 127.0.0.1 nothing listens on (bound, then closed).
    private func closedPort() throws -> UInt16 {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        defer { close(fd) }
        var addr = sockaddr_in()
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_addr.s_addr = inet_addr("127.0.0.1")
        addr.sin_port = 0
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        let ok = withUnsafeMutablePointer(to: &addr) { p in
            p.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(fd, $0, len) == 0 && getsockname(fd, $0, &len) == 0 }
        }
        guard ok else { throw Unwrapped(description: "bind failed") }
        return UInt16(bigEndian: addr.sin_port)
    }

    // MARK: Nearby devices

    func testNearbyDevicesStartsEmpty() async throws {
        // Case: a fresh Mac, no Bonjour results yet.
        // Expected: nearbyDevices [], pendingInvite nil.
        let core = try makeCore("Mac")
        let near = await core.nearbyDevices()
        XCTAssertEqual(near, [])
        let pending = await core.pendingInvite()
        XCTAssertNil(pending)
    }

    func testNearbyListsOnlyDevicesThatAcceptInvites() async throws {
        // Case: Bonjour reports an iPhone advertising i=1 (no group), an old Mac without i=1, and a
        // device in another group (g set, i=1).
        // Expected: nearbyDevices lists the iPhone (model, kind, code, not in another group) and the
        // other-group device (inOtherGroup true); never the old Mac.
        let core = try makeCore("Mac")
        let port = try closedPort()
        let phone = PeerEndpoint(host: "127.0.0.1", port: port, name: "iPhone 17", kind: .iphone, shortCode: "1234", groupTag: nil,
                                 instanceName: "lp-phone", acceptsInvites: true)
        let old = PeerEndpoint(host: "127.0.0.1", port: port, name: "Mac", kind: .mac, shortCode: "5678", groupTag: nil,
                               instanceName: "lp-old", acceptsInvites: false)
        let other = PeerEndpoint(host: "127.0.0.1", port: port, name: "iPad", kind: .ipad, shortCode: "9012", groupTag: "0011223344556677",
                                 instanceName: "lp-other", acceptsInvites: true)
        await core.peersChanged([phone, old, other])
        let near = await core.nearbyDevices().sorted { $0.id < $1.id }
        XCTAssertEqual(near, [
            NearbyDevice(id: "lp-other", model: "iPad", kind: .ipad, shortCode: "9012", inOtherGroup: true),
            NearbyDevice(id: "lp-phone", model: "iPhone 17", kind: .iphone, shortCode: "1234", inOtherGroup: false),
        ])
        // Bonjour no longer sees them: the list empties.
        await core.peersChanged([])
        let after = await core.nearbyDevices()
        XCTAssertEqual(after, [])
    }

    func testInviteOfAnUnknownOrUnreachableDeviceSaysCouldNotReach() async throws {
        // Case: invite(nearbyId:) of an id Bonjour never reported, and of a listed device whose port is
        // closed, as my device and as a new person.
        // Expected: .other("Couldn't reach that device. Make sure FaveShare is open on it and it is on the same Wi-Fi.")
        // each time; no group is made on this device.
        let core = try makeCore("Mac")
        let ep = PeerEndpoint(host: "127.0.0.1", port: try closedPort(), name: "iPhone", kind: .iphone, shortCode: "1234", groupTag: nil,
                              instanceName: "lp-gone", acceptsInvites: true)
        await core.peersChanged([ep])
        for (label, id, mine) in [("unknown, family", "lp-never", false), ("unknown, mine", "lp-never", true),
                                  ("closed port, family", "lp-gone", false), ("closed port, mine", "lp-gone", true)] {
            let e = await caught { _ = try await core.invite(nearbyId: id, mine: mine) }
            XCTAssertEqual(e, .other(couldNotReachNearby), label)
        }
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
    }

    func testAnswerOrCancelWithoutAnInvitation() async throws {
        // Case: no invitation here: answerInvite(accept: true / false) and cancelInvite of made-up ids.
        // Expected: answering throws .other("The invitation is no longer open. Ask them to invite you again.")
        // both ways and emits nothing; cancelInvite is a no-op; still no group.
        let core = try makeCore("Mac")
        let rec = EventRecorder(core)
        for accept in [true, false] {
            let e = await caught { try await core.answerInvite(id: 42, accept: accept, name: "Anna") }
            XCTAssertEqual(e, .other(noLongerOpen), "accept \(accept)")
        }
        await core.cancelInvite(id: 42)
        await core.cancelInvite(id: .max)
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(rec.all.contains(.membersChanged), "\(rec.all)")
    }

    // MARK: QR invites

    func testNewInviteNeedsAGroup() async throws {
        // Case: on a device without a group: newInvite(myDevice: false) (invite to a shared group); then
        // newInvite(myDevice: true) ("Add my device"); then newDeviceCode and newInvite(myDevice: false) again.
        // Expected (1.1): a shared-group invitation needs a group: .noGroup, and still no group; "Add my device"
        // makes My devices of one first (a device alone has them), so it returns an invite with myDevice true and
        // the device is now in a group (not in a shared group, just this device); after that newDeviceCode and
        // the shared-group invite succeed too (myDevice false).
        let core = try makeCore("Mac")
        let e = await caught { _ = try await core.newInvite(myDevice: false) }
        XCTAssertEqual(e, .noGroup)
        let before = try await core.groupState()
        XCTAssertFalse(before.hasGroup)
        let mine = try await core.newInvite(myDevice: true)
        XCTAssertTrue(mine.myDevice)
        let g = try await core.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.inShared)
        XCTAssertEqual(g.members.map(\.isThisDevice), [true])
        let code = try await core.newDeviceCode()
        XCTAssertNotNil(code.range(of: "^[A-Z0-9]{4}-[A-Z0-9]{4}$", options: .regularExpression), code)
        let family = try await core.newInvite(myDevice: false)
        XCTAssertFalse(family.myDevice)
    }

    func testNewInviteShapeExpiryAndPort() async throws {
        // Case: in a group with the network on: newInvite(myDevice: true), then (myDevice: false).
        // Expected: codes "XXXX-XXXX" from the code alphabet, different each time; myDevice echoed;
        // expiresAt 10 minutes from now (± 5 s); port = the advertised port; the QR URL carries
        // host, port, code and k=mine / k=family.
        let core = try makeCore("Mac")
        try await core.createGroup(password: password)
        await core.setNetworkAllowed(true)
        let port = try unwrap(await core.discoveryInfo()).port
        let mine = try await core.newInvite(myDevice: true)
        let family = try await core.newInvite(myDevice: false)
        for (label, inv, expectMine) in [("mine", mine, true), ("family", family, false)] {
            XCTAssertNotNil(inv.code.range(of: "^[A-Z0-9]{4}-[A-Z0-9]{4}$", options: .regularExpression), "\(label): \(inv.code)")
            XCTAssertEqual(inv.myDevice, expectMine, label)
            XCTAssertEqual(inv.expiresAt.timeIntervalSinceNow, 600, accuracy: 5, label)
            XCTAssertEqual(inv.port, port, label)
            let url = try unwrap(inv.url(host: "10.0.0.2"), label)
            let items = Dictionary(uniqueKeysWithValues: (URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []).map { ($0.name, $0.value ?? "") })
            XCTAssertEqual(items, ["h": "10.0.0.2", "p": String(port), "c": inv.code, "k": expectMine ? "mine" : "family"], label)
        }
        XCTAssertNotEqual(mine.code, family.code)
    }

    func testJoinWithInviteErrors() async throws {
        // Case: joinWithInvite against a closed port; against a real group device with a made-up code;
        // from a device that already has its own group, with a shared-group ("family") invite.
        // Expected: "Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it.";
        // .wrongDeviceCode, and the joiner stays without a group; (1.1) the device with its own group joins A's
        // shared group as a new person and keeps its My devices: no error, inShared, isTeam, members C and A.
        let a = try makeCore("A")
        try await a.createGroup(password: password)
        let port = try unwrap(await a.discoveryInfo()).port
        let b = try makeCore("B")
        let closed = PeerEndpoint(host: "127.0.0.1", port: try closedPort(), name: "A", kind: .mac, shortCode: nil, groupTag: nil)
        let e1 = await caught { try await b.joinWithInvite(endpoint: closed, code: "ABCD-EFGH", name: nil) }
        XCTAssertEqual(e1, .other(couldNotReachJoin))
        let ep = PeerEndpoint(host: "127.0.0.1", port: port, name: "A", kind: .mac, shortCode: nil, groupTag: nil)
        let e2 = await caught { try await b.joinWithInvite(endpoint: ep, code: "ABCD-EFGH", name: "Anna") }
        XCTAssertEqual(e2, .wrongDeviceCode)
        let gb = try await b.groupState()
        XCTAssertFalse(gb.hasGroup)
        let c = try makeCore("C")
        try await c.createGroup(password: "c's own long password")
        let code = try await a.newInvite(myDevice: false).code
        let e3 = await caught { try await c.joinWithInvite(endpoint: ep, code: code, name: nil) }
        XCTAssertNil(e3)
        let gc = try await c.groupState()
        XCTAssertTrue(gc.inShared)
        XCTAssertTrue(gc.isTeam)
        XCTAssertEqual(Set(gc.members.map(\.name)), ["C", "A"])
    }

    // MARK: Leaving and removing people

    func testLeaveGroupWithoutAGroupIsNoGroup() async throws {
        // Case: leaveGroup on a fresh device.
        // Expected: .noGroup, and no membersChanged event from the bridge.
        let core = try makeCore("Mac")
        let rec = EventRecorder(core)
        let e = await caught { try await core.leaveGroup() }
        XCTAssertEqual(e, .noGroup)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(rec.all.contains(.membersChanged))
    }

    func testLeaveTheOnlyDeviceGroupThenMakeANewOne() async throws {
        // Case: a one-device group with a favorite; leaveGroup; createGroup again.
        // Expected: after leaving: hasGroup false, removedFromGroup false (it left, it was not removed),
        // sync phase noGroup, the favorite kept, events membersChanged and syncStatusChanged; a new
        // group can be made with a new password and revealPassword shows it.
        let core = try makeCore("Mac")
        try await core.createGroup(password: password)
        let id = try await core.createText(title: "Keep", body: "kept after leaving", kind: .text, collectionId: nil)
        let rec = EventRecorder(core)
        try await core.leaveGroup()
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
        XCTAssertEqual(g.members.map(\.id), [core.deviceId])
        let phase = await core.syncStatus().phase
        XCTAssertEqual(phase, .noGroup)
        let body = try await core.favorite(id: id).body
        XCTAssertEqual(body, "kept after leaving")
        await rec.wait("membersChanged") { $0 == .membersChanged }
        await rec.wait("syncStatusChanged") { $0 == .syncStatusChanged }
        try await core.createGroup(password: "another long password")
        let again = try await core.groupState()
        XCTAssertTrue(again.hasGroup)
        XCTAssertFalse(again.autoPassword)
        let pw = try await core.revealPassword()
        XCTAssertEqual(pw, "another long password")
    }

    func testRemovePersonErrors() async throws {
        // Case: removePerson without a group; in a one-device group: of my own person, of an unknown
        // well-formed person id, of a malformed id.
        // Expected: no group → .notFound (nobody to remove); me → .invalid("that is you: remove your devices
        // one by one or leave"); unknown → .notFound; malformed → .notFound (as removeMember). The group is unchanged.
        let core = try makeCore("Mac")
        let e0 = await caught { try await core.removePerson(personId: String(repeating: "a", count: 32)) }
        XCTAssertEqual(e0, .notFound)
        try await core.createGroup(password: password)
        let me = try unwrap(try await core.groupState().myPersonId)
        let e1 = await caught { try await core.removePerson(personId: me) }
        XCTAssertEqual(e1, .invalid("that is you: remove your devices one by one or leave"))
        let e2 = await caught { try await core.removePerson(personId: String(repeating: "b", count: 32)) }
        XCTAssertEqual(e2, .notFound)
        let e3 = await caught { try await core.removePerson(personId: "not-an-id") }
        XCTAssertEqual(e3, .notFound)
        let g = try await core.groupState()
        XCTAssertTrue(g.hasGroup)
    }

    func testPersonAndDeviceNamesThatAreRefused() async throws {
        // Case: in a group: setPersonName "", "   ", "\u{7}"; renameThisDevice "" and " \n ".
        // Expected: person → .invalid("name not accepted") (the core's wording, not reworded); device →
        // .invalid("Give this device a name."). Names unchanged.
        let core = try makeCore("Studio Mac")
        try await core.createGroup(password: password, personName: "Wen")
        for n in ["", "   ", "\u{7}"] {
            let e = await caught { try await core.setPersonName(n) }
            XCTAssertEqual(e, .invalid("name not accepted"), "person \(n.debugDescription)")
        }
        for n in ["", " \n "] {
            let e = await caught { try await core.renameThisDevice(n) }
            XCTAssertEqual(e, .invalid("Give this device a name."), "device \(n.debugDescription)")
        }
        let g = try await core.groupState()
        XCTAssertEqual(g.myPersonName, "Wen")
        XCTAssertEqual(core.deviceName, "Studio Mac")
    }

    // MARK: Clipboard clips

    func testLocalClipsHaveNoSenderOrReceivedFile() async throws {
        // Case: a text clip and an image clip copied on this device.
        // Expected: fromDevice nil and receivedFile nil on both; the image's mime "image/png".
        let core = try makeCore("Mac")
        let t = try unwrap(try await core.recordClip(NewClip(content: .text("here"), sourceApp: nil)))
        let png = try XCTUnwrap(LocalTests.png(width: 4, height: 4))
        let i = try unwrap(try await core.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil)))
        let h = try await core.history(search: "")
        let tc = try unwrap(h.first { $0.id == t }), ic = try unwrap(h.first { $0.id == i })
        XCTAssertNil(tc.fromDevice)
        XCTAssertNil(tc.receivedFile)
        XCTAssertNil(ic.fromDevice)
        XCTAssertNil(ic.receivedFile)
        XCTAssertEqual(ic.mime, "image/png")
    }

    func testDownloadClipErrors() async throws {
        // Case: downloadClip of an unknown id and of a malformed id.
        // Expected: .notFound for both; no historyChanged from the bridge.
        let core = try makeCore("Mac")
        let rec = EventRecorder(core)
        let e1 = await caught { try await core.downloadClip(id: missingClip) }
        XCTAssertEqual(e1, .notFound)
        let e2 = await caught { try await core.downloadClip(id: "xyz") }
        XCTAssertEqual(e2, .notFound)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(rec.all.contains(.historyChanged))
    }

    func testAPictureFileThatComesBackAsImageDataStaysOneEntry() async throws {
        // Case: "Prices.png" is copied in Finder; the same picture comes back from the iPhone's clipboard
        // (Universal Clipboard) as image data; then a different picture is copied.
        // Expected: the returning picture is no new clip (nil), History still has the one entry "Prices.png"
        // from Finder; the different picture gets its own entry.
        let core = try makeCore("Mac")
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-echo-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let png = try XCTUnwrap(LocalTests.png(width: 8, height: 8))
        let url = dir.appendingPathComponent("Prices.png")
        try png.write(to: url)
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: url, bookmark: nil, nameOnly: false), sourceApp: "Finder")))
        let back = try await core.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: "Claude"))
        XCTAssertNil(back)
        let one = try await core.history(search: "")
        XCTAssertEqual(one.map(\.id), [id])
        XCTAssertEqual(one.first?.text, "Prices.png")
        XCTAssertEqual(one.first?.sourceApp, "Finder")
        let other = try XCTUnwrap(LocalTests.png(width: 9, height: 9))
        _ = try unwrap(try await core.recordClip(NewClip(content: .imageData(other, mime: "image/png"), sourceApp: nil)))
        let two = try await core.history(search: "")
        XCTAssertEqual(two.count, 2)
    }

    func testClipThumbnailRoundTripAndErrors() async throws {
        // Case: clipThumbnail of an unknown id; setClipThumbnail on an unknown id; on an image clip
        // (a 1 KB "JPEG"), read back; an empty preview and one of 24 KB + 1 byte; one of exactly 24 KB.
        // Expected: nil; the unknown id is ignored (no error, still nil — as MockCore: the clip may have
        // been removed meanwhile); the same bytes back; empty and oversized refused with
        // .invalid("preview too large") and the earlier preview kept; exactly 24 KB accepted.
        let core = try makeCore("Mac")
        let none = await core.clipThumbnail(id: missingClip)
        XCTAssertNil(none)
        try await core.setClipThumbnail(id: missingClip, jpeg: Data([0xFF, 0xD8]))
        let stillNone = await core.clipThumbnail(id: missingClip)
        XCTAssertNil(stillNone)
        let png = try XCTUnwrap(LocalTests.png(width: 4, height: 4))
        let id = try unwrap(try await core.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil)))
        let before = await core.clipThumbnail(id: id)
        XCTAssertNil(before)
        let jpeg = Data([0xFF, 0xD8]) + Data(repeating: 7, count: 1_000) + Data([0xFF, 0xD9])
        try await core.setClipThumbnail(id: id, jpeg: jpeg)
        let back = await core.clipThumbnail(id: id)
        XCTAssertEqual(back, jpeg)
        for (label, bad) in [("empty", Data()), ("24 KB + 1", Data(repeating: 1, count: 24 * 1024 + 1))] {
            let e = await caught { try await core.setClipThumbnail(id: id, jpeg: bad) }
            XCTAssertEqual(e, .invalid("preview too large"), label)
        }
        let kept = await core.clipThumbnail(id: id)
        XCTAssertEqual(kept, jpeg)
        let max = Data(repeating: 2, count: 24 * 1024)
        try await core.setClipThumbnail(id: id, jpeg: max)
        let atLimit = await core.clipThumbnail(id: id)
        XCTAssertEqual(atLimit, max)
    }

    // MARK: Settings

    func testClipboardSettingsDefaultsRoundTripAndClamping() async throws {
        // Case: defaults; clipboardSync off with 10 minutes; then 60; then 0 and -5 minutes; then 100 000.
        // Expected: defaults clipboardSync true, clipFileMinutes 30; each value read back; 0 and -5 are
        // stored as 1 (the bridge clamps to ≥ 1); 100 000 is stored as 1 440 (the core's 24 h cap).
        let core = try makeCore("Mac")
        let d = await core.settings()
        XCTAssertTrue(d.clipboardSync)
        XCTAssertEqual(d.clipFileMinutes, 30)
        let rows: [(Bool, Int, Int)] = [(false, 10, 10), (true, 60, 60), (true, 0, 1), (false, -5, 1), (true, 100_000, 1_440)]
        for (sync, minutes, expected) in rows {
            var s = await core.settings()
            s.clipboardSync = sync
            s.clipFileMinutes = minutes
            try await core.updateSettings(s)
            let r = await core.settings()
            XCTAssertEqual(r.clipboardSync, sync, "\(minutes)")
            XCTAssertEqual(r.clipFileMinutes, expected, "\(minutes)")
        }
    }

    // MARK: Model name

    func testModelNameIsAdvertisedInsteadOfTheDeviceName() async throws {
        // Case: an iPhone named "Wen's iPhone" started with modelName "iPhone 17", in the foreground; and
        // one without a model name.
        // Expected: TXT n = "iPhone 17" / "iPhone" and k = "iphone"; the device name never appears in any TXT value.
        let named = try makeCore("Wen's iPhone", kind: .iphone, modelName: "iPhone 17")
        let plain = try makeCore("Anna's iPhone", kind: .iphone)
        for (core, model) in [(named, "iPhone 17"), (plain, "iPhone")] {
            await core.setNetworkAllowed(true)
            await core.setForeground(true)
            await eventually("\(model) advertises") { await core.discoveryInfo() != nil }
            let txt = try unwrap(await core.discoveryInfo()).txt
            XCTAssertEqual(txt["n"], model)
            XCTAssertEqual(txt["k"], "iphone")
            XCTAssertFalse(txt.values.contains { $0.contains(core.deviceName) }, "\(txt)")
        }
    }

    // MARK: Group state

    func testPasswordGroupIsNotAutoPassword() async throws {
        // Case: createGroup with a typed password.
        // Expected: autoPassword false, isTeam false, revealPassword the typed password.
        let core = try makeCore("Mac")
        try await core.createGroup(password: password, personName: "Wen")
        let g = try await core.groupState()
        XCTAssertFalse(g.autoPassword)
        XCTAssertFalse(g.isTeam)
        let pw = try await core.revealPassword()
        XCTAssertEqual(pw, password)
    }
}
