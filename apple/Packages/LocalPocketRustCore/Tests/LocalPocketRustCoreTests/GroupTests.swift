import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// Group and sync calls on one `RustCore` (no peer), plus join failures against a real listener.
final class GroupTests: RustCoreTestCase {
    let password = "correct horse battery"

    func testNoGroupState() async throws {
        // Case: a fresh core.
        // Expected: hasGroup false, one member (this device, online, "This device", .thisDevice, favoriteCount 0),
        // not removed, no nudge, not a team; syncStatus noGroup 0/0/0; revealPassword nil.
        let core = try makeCore("Studio Mac")
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
        XCTAssertFalse(g.passwordChangeRecommended)
        XCTAssertFalse(g.isTeam)
        XCTAssertEqual(g.members.count, 1)
        let me = try XCTUnwrap(g.members.first)
        XCTAssertEqual(me.id, core.deviceId)
        XCTAssertEqual(me.name, "Studio Mac")
        XCTAssertEqual(me.kind, .mac)
        XCTAssertTrue(me.isThisDevice)
        XCTAssertTrue(me.online)
        XCTAssertEqual(me.status, "This device")
        XCTAssertEqual(me.statusCode, .thisDevice)
        XCTAssertEqual(me.favoriteCount, 0)
        XCTAssertEqual(g.shortCode?.count, 4)
        let s = await core.syncStatus()
        XCTAssertEqual(s, SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0))
        let pw = try await core.revealPassword()
        XCTAssertNil(pw)
    }

    func testCreateGroupWithPersonName() async throws {
        // Case: createGroup with person name "Wen"; then setPersonName("Wen X"); 2 favorites.
        // Expected: hasGroup, myPersonName "Wen" then "Wen X", my device lists favoriteCount 2, not a team,
        // revealPassword = the password, idle with no peers (0 online, 0 total).
        let core = try makeCore("Studio Mac")
        _ = try await core.createText(title: nil, body: "1", kind: .text, collectionId: nil)
        _ = try await core.createText(title: nil, body: "2", kind: .text, collectionId: nil)
        try await core.createGroup(password: password, personName: "Wen")
        var g = try await core.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertEqual(g.myPersonName, "Wen")
        XCTAssertNotNil(g.myPersonId)
        XCTAssertFalse(g.isTeam)
        XCTAssertEqual(g.members.map(\.favoriteCount), [2])
        XCTAssertEqual(g.members.first?.personId, g.myPersonId)
        try await core.setPersonName("Wen X")
        g = try await core.groupState()
        XCTAssertEqual(g.myPersonName, "Wen X")
        let pw = try await core.revealPassword()
        XCTAssertEqual(pw, password)
        let s = await core.syncStatus()
        XCTAssertEqual(s.onlinePeers, 0)
        XCTAssertEqual(s.totalPeers, 0)
    }

    func testCreateGroupTwiceIsRefused() async throws {
        // Case: createGroup, then createGroup again.
        // Expected: .invalid("This device is already in a sync group.").
        let core = try makeCore("Mac")
        try await core.createGroup(password: password)
        let e = await caught { try await core.createGroup(password: "another long password") }
        XCTAssertEqual(e, .invalid("This device is already in a sync group."))
        let pw = try await core.revealPassword()
        XCTAssertEqual(pw, password, "the first password stays")
    }

    func testPasswordLengthBoundary() async throws {
        // Case: 9-character and exactly 10-character passwords; a 10-character CJK password.
        // Expected: 9 → .invalid("Use at least 10 characters."); 10 → group created (MockCore rule: count >= 10).
        let a = try makeCore("A")
        let e = await caught { try await a.createGroup(password: "123456789") }
        XCTAssertEqual(e, .invalid("Use at least 10 characters."))
        try await a.createGroup(password: "1234567890")
        let ga = try await a.groupState().hasGroup
        XCTAssertTrue(ga)
        let b = try makeCore("B")
        try await b.createGroup(password: "一二三四五六七八九十")
        let gb = try await b.groupState().hasGroup
        XCTAssertTrue(gb)
    }

    func testChangePasswordRules() async throws {
        // Case: changePassword without a group; with a short password; with a valid one.
        // Expected: .noGroup; .invalid("Use at least 10 characters."); then revealPassword returns the new one.
        let core = try makeCore("Mac")
        let e1 = await caught { try await core.changePassword("a long enough password") }
        XCTAssertEqual(e1, .noGroup)
        try await core.createGroup(password: password)
        let e2 = await caught { try await core.changePassword("short") }
        XCTAssertEqual(e2, .invalid("Use at least 10 characters."))
        try await core.changePassword("a long enough password")
        let pw = try await core.revealPassword()
        XCTAssertEqual(pw, "a long enough password")
    }

    func testNewDeviceCodeShapeAndReplacement() async throws {
        // Case: newDeviceCode on a device without a group (1.1: "Add my device" makes My devices of one first), then
        // again; then createGroup.
        // Expected: the first call gives a code and the device is now in My devices alone (hasGroup, not in a shared
        // group, one member: this device, autoPassword: nobody knows the random password); both codes "XXXX-XXXX"
        // (9 chars, dash at 4, upper-case letters/digits), the second differs from the first; createGroup is then
        // .invalid("This device is already in a sync group.").
        let core = try makeCore("Mac")
        let c1 = try await core.newDeviceCode()
        let g = try await core.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.inShared)
        XCTAssertEqual(g.members.map(\.isThisDevice), [true])
        XCTAssertTrue(g.autoPassword)
        let c2 = try await core.newDeviceCode()
        let e = await caught { try await core.createGroup(password: self.password) }
        XCTAssertEqual(e, .invalid("This device is already in a sync group."))
        for c in [c1, c2] {
            XCTAssertEqual(c.count, 9, c)
            XCTAssertEqual(Array(c)[4], "-", c)
            XCTAssertTrue(c.replacingOccurrences(of: "-", with: "").allSatisfy { ($0.isLetter && $0.isUppercase) || $0.isNumber }, c)
        }
        XCTAssertNotEqual(c1, c2)
    }

    func testSetPersonNameWithoutGroup() async throws {
        // Case: setPersonName before any group.
        // Expected: .noGroup.
        let core = try makeCore("Mac")
        let e = await caught { try await core.setPersonName("Wen") }
        XCTAssertEqual(e, .noGroup)
    }

    func testRenameThisDevice() async throws {
        // Case: rename to "  Office Mac  ", to a name with control characters, to 80 characters, to blank.
        // Expected: "Office Mac"; control characters dropped; 64 characters kept; blank → .invalid("Give this device a name.")
        // and the name is unchanged (same rules as MockCore).
        let core = try makeCore("Mac")
        try await core.renameThisDevice("  Office Mac  ")
        XCTAssertEqual(core.deviceName, "Office Mac")
        let g = try await core.groupState()
        XCTAssertEqual(g.members.first?.name, "Office Mac")
        try await core.renameThisDevice("Ki\u{0007}tchen\u{0000}")
        XCTAssertEqual(core.deviceName, "Kitchen")
        try await core.renameThisDevice(String(repeating: "x", count: 80))
        XCTAssertEqual(core.deviceName, String(repeating: "x", count: 64))
        for blank in ["", "   ", "\n\t"] {
            let e = await caught { try await core.renameThisDevice(blank) }
            XCTAssertEqual(e, .invalid("Give this device a name."), "'\(blank)'")
        }
        XCTAssertEqual(core.deviceName, String(repeating: "x", count: 64))
    }

    func testRemoveMemberErrors() async throws {
        // Case: removeMember of self, of an unknown id and of a malformed id, in a group.
        // Expected: unknown → .notFound; malformed → .notFound; self → .invalid("cannot remove this device")
        // (Build 5 core, lp-ffi tests group_sync.rs; MockCore silently ignores it — the apps never offer it).
        let core = try makeCore("Mac")
        try await core.createGroup(password: password)
        let eUnknown = await caught { try await core.removeMember(deviceId: String(repeating: "a", count: 32)) }
        XCTAssertEqual(eUnknown, .notFound)
        let eBad = await caught { try await core.removeMember(deviceId: "xyz") }
        XCTAssertEqual(eBad, .notFound)
        let eSelf = await caught { try await core.removeMember(deviceId: core.deviceId) }
        XCTAssertEqual(eSelf, .invalid("cannot remove this device"))
        let g = try await core.groupState()
        XCTAssertTrue(g.hasGroup)
    }

    func testSyncStatusPhasesOnOneDevice() async throws {
        // Case: Mac in a group: network on → idle; network off → offline; paused → paused; iPhone off network → waitingForWiFi.
        // Expected: the per-step phase.
        let mac = try makeCore("Mac")
        try await mac.createGroup(password: password)
        await eventually("idle") { await mac.syncStatus().phase == .idle }
        await mac.setNetworkAllowed(false)
        let p1 = await mac.syncStatus().phase
        XCTAssertEqual(p1, .offline)
        var s = await mac.settings()
        s.syncPaused = true
        try await mac.updateSettings(s)
        let p2 = await mac.syncStatus().phase
        XCTAssertEqual(p2, .paused)
        let phone = try makeCore("iPhone", kind: .iphone)
        try await phone.createGroup(password: password)
        await phone.setNetworkAllowed(false)
        let p3 = await phone.syncStatus().phase
        XCTAssertEqual(p3, .waitingForWiFi)
    }

    func testDiscoveryInfoFollowsTheNetworkAndGroup() async throws {
        // Case: Mac without a group (network on), in a group, network off, network on again.
        // Expected: without a group it still advertises (so a new device can find it) but with no "g" key;
        // in a group TXT has "g"; nil while the network is off; back afterwards.
        let core = try makeCore("Mac")
        await core.setNetworkAllowed(true)
        let before = await core.discoveryInfo()
        XCTAssertEqual(before?.serviceType, "_localpocket._tcp")
        XCTAssertNil(before?.txt["g"])
        XCTAssertEqual(before?.txt["k"], "mac")
        XCTAssertEqual(before?.txt["n"], "Mac")
        try await core.createGroup(password: password)
        let inGroup = await core.discoveryInfo()
        XCTAssertNotNil(inGroup?.txt["g"])
        XCTAssertEqual(inGroup?.txt["c"]?.count, 4)
        XCTAssertGreaterThan(inGroup?.port ?? 0, 0)
        XCTAssertTrue(inGroup?.instanceName.hasPrefix("lp-") ?? false)
        await core.setNetworkAllowed(false)
        let off = await core.discoveryInfo()
        XCTAssertNil(off)
        await core.setNetworkAllowed(true)
        // setNetworkAllowed waits at most 0.5 s for the listener; under load it may take longer.
        await eventually("advertises again") { await core.discoveryInfo() != nil }
        let on = await core.discoveryInfo()
        XCTAssertEqual(on?.instanceName, inGroup?.instanceName, "same instance name across gate changes")
    }

    func testPhoneAdvertisesOnlyInTheForeground() async throws {
        // Case: iPhone in a group with the network on: foreground, background, foreground.
        // Expected: advertises; nil in the background; advertises again.
        let phone = try makeCore("iPhone", kind: .iphone)
        try await phone.createGroup(password: password)
        await phone.setNetworkAllowed(true)
        await phone.setForeground(true)
        let fg = await phone.discoveryInfo()
        XCTAssertEqual(fg?.txt["k"], "iphone")
        XCTAssertEqual(fg?.txt["n"], "iPhone")
        await phone.setForeground(false)
        await eventually("no advert in the background") { await phone.discoveryInfo() == nil }
        await phone.setForeground(true)
        await eventually("advertises again in the foreground") { await phone.discoveryInfo() != nil }
        let again = await phone.discoveryInfo()
        XCTAssertEqual(again?.instanceName, fg?.instanceName)
    }

    func testAddPeerAndPeersChanged() async throws {
        // Case: addPeer with a valid loopback address; with an empty host; peersChanged with unrelated endpoints.
        // Expected: valid → no error; empty host → a CoreError (.invalid or .other); peersChanged returns.
        let core = try makeCore("Mac")
        try await core.createGroup(password: password)
        try await core.addPeer(host: "127.0.0.1", port: 9)
        let e = await caught { try await core.addPeer(host: "", port: 9) }
        XCTAssertNotNil(e)
        await core.peersChanged([PeerEndpoint(host: "127.0.0.1", port: 1, name: "X", kind: .mac, shortCode: "0000", groupTag: "nope")])
        await core.peersChanged([])
        await core.syncNow()
        let g = try await core.groupState()
        XCTAssertEqual(g.members.count, 1, "nothing joined")
    }

    // MARK: Join failures

    func testJoinUnreachableHostSaysCouldNotReach() async throws {
        // Case: A in a group gives its port, then shuts down; B joins that port.
        // Expected: .other("Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it.").
        let a = try makeCore("A")
        try await a.createGroup(password: password)
        let port = try unwrap(await a.discoveryInfo()).port
        await a.shutdown()
        let b = try makeCore("B")
        let e = await caught { try await b.join(endpoint: PeerEndpoint(host: "127.0.0.1", port: port, name: "A", kind: .mac, shortCode: nil, groupTag: nil),
                                                password: self.password, as: .newPerson(name: nil)) }
        XCTAssertEqual(e, .other("Couldn't reach that device. Make sure it is on the same Wi-Fi and FaveShare is open on it."))
        let g = try await b.groupState()
        XCTAssertFalse(g.hasGroup)
    }

    func testJoinADeviceThatHasNoGroup() async throws {
        // Case: B joins A, which is not in a group (listening for setup).
        // Expected: a CoreError (A cannot admit anyone) and B stays without a group.
        let a = try makeCore("A")
        await a.setNetworkAllowed(true)
        let port = try unwrap(await a.discoveryInfo()).port
        let b = try makeCore("B")
        let e = await caught { try await b.join(endpoint: PeerEndpoint(host: "127.0.0.1", port: port, name: "A", kind: .mac, shortCode: nil, groupTag: nil),
                                                password: self.password, as: .newPerson(name: nil)) }
        XCTAssertNotNil(e)
        let g = try await b.groupState()
        XCTAssertFalse(g.hasGroup)
    }

    func testWrongPasswordCountdownThenLockout() async throws {
        // Case: B tries a wrong password six times against A.
        // Expected: (Build 5, lp-ffi group_sync.rs) attemptsLeft 4, 3, 2, 1, 0, then .tooManyAttempts with a
        // wait of 1…300 s; then even the right password is refused with .tooManyAttempts.
        let a = try makeCore("A")
        try await a.createGroup(password: password)
        let port = try unwrap(await a.discoveryInfo()).port
        let b = try makeCore("B")
        let ep = PeerEndpoint(host: "127.0.0.1", port: port, name: "A", kind: .mac, shortCode: nil, groupTag: nil)
        var got: [CoreError?] = []
        for _ in 0..<6 { got.append(await caught { try await b.join(endpoint: ep, password: "wrong password!", as: .newPerson(name: nil)) }) }
        XCTAssertEqual(Array(got.prefix(5)), [.wrongPassword(attemptsLeft: 4), .wrongPassword(attemptsLeft: 3), .wrongPassword(attemptsLeft: 2),
                                              .wrongPassword(attemptsLeft: 1), .wrongPassword(attemptsLeft: 0)])
        guard case .tooManyAttempts(let secs)?? = got.last else { return XCTFail("6th: \(String(describing: got.last))") }
        XCTAssertTrue((1...300).contains(secs), "\(secs)")
        // While locked out, even the right password is refused.
        let locked = await caught { try await b.join(endpoint: ep, password: self.password, as: .newPerson(name: nil)) }
        if case .tooManyAttempts? = locked {} else { XCTFail("right password during lockout: \(String(describing: locked))") }
    }

    func testJoinWhileAlreadyInAGroup() async throws {
        // Case (1.1: My devices and a shared group are two memberships): B has its own group (My devices of one) and
        // joins A with the password as a new person; then B, by now linked with B2, joins A as A's device, twice.
        // Expected: the first join succeeds: B keeps its own My devices and is now in a shared group with A (inShared,
        // isTeam, members B and A). Joining as A's device succeeds and B2 comes along (protocol §3.7): B and A both list
        // A, B and B2 as one person's devices. The second time B is in that group already:
        // .invalid("This device is already in a sync group."), members unchanged.
        let a = try makeCore("A")
        try await a.createGroup(password: password)
        await a.setNetworkAllowed(true)
        let port = try unwrap(await a.discoveryInfo()).port
        let b = try makeCore("B")
        await b.setNetworkAllowed(true)
        try await b.createGroup(password: "b's own long password")
        let epA = PeerEndpoint(host: "127.0.0.1", port: port, name: "A", kind: .mac, shortCode: nil, groupTag: nil)
        try await b.join(endpoint: epA, password: password, as: .newPerson(name: nil))
        let gb = try await b.groupState()
        XCTAssertTrue(gb.hasGroup)
        XCTAssertTrue(gb.inShared)
        XCTAssertTrue(gb.isTeam)
        XCTAssertEqual(Set(gb.members.map(\.name)), ["B", "A"])
        // B links a second device of its own (password join as B's device).
        let portB = try unwrap(await b.discoveryInfo()).port
        let b2 = try makeCore("B2")
        await b2.setNetworkAllowed(true)
        let code = try await b.newDeviceCode()
        try await b2.join(endpoint: PeerEndpoint(host: "127.0.0.1", port: portB, name: "B", kind: .mac, shortCode: nil, groupTag: nil),
                          password: "b's own long password", as: .myDevice(code: code))
        let first = try await a.newDeviceCode()
        try await b.join(endpoint: epA, password: password, as: .myDevice(code: first))
        // Leaving the old shared group needs devices that see each other (Bonjour), which this test has not; that part
        // is covered by lp-node's merge_my_devices tests, so inShared and isTeam are not checked from here on.
        for (name, core) in [("B", b), ("A", a)] {
            await eventually("\(name) lists A, B and B2 as one person's devices") {
                let g = try await core.groupState()
                return g.members.map(\.name).sorted() == ["A", "B", "B2"] && g.people.count == 1
            }
        }

        let second = try await a.newDeviceCode()
        let e = await caught { try await b.join(endpoint: epA, password: self.password, as: .myDevice(code: second)) }
        XCTAssertEqual(e, .invalid("This device is already in a sync group."))
        let after = try await b.groupState()
        XCTAssertEqual(after.members.map(\.name).sorted(), ["A", "B", "B2"])
    }
}
