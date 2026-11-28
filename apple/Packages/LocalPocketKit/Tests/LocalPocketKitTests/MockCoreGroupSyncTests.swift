import XCTest
@testable import LocalPocketKit

/// MockCore as a sync group member: group setup, joining, removing, sync status, the simulated
/// link between two devices (delivery states, offline queue, conflicts) and the event stream.
final class MockCoreGroupSyncTests: XCTestCase {
    private var tmp: URL!

    override func setUpWithError() throws { tmp = try makeTempDir("lp-mock-sync") }
    override func tearDown() { try? FileManager.default.removeItem(at: tmp) }

    private let macEndpoint = PeerEndpoint(host: "macbook.local", port: 47_600, name: "MacBook", kind: .mac, shortCode: "4F2K", groupTag: nil)

    /// A Mac and an iPhone in one group, syncing after 20 ms.
    private func pair(phoneSeeded: Bool = true, phoneInGroup: Bool = true) -> (mac: MockCore, phone: MockCore) {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: phoneSeeded, hasGroup: phoneInGroup)
        mac.syncDelay = .milliseconds(20)
        phone.syncDelay = .milliseconds(20)
        MockCore.link(mac, phone)
        return (mac, phone)
    }

    private func arrived(_ id: String, on core: MockCore) async -> Bool {
        await eventually { (try? await core.favorite(id: id)) != nil }
    }

    private func delivery(_ id: String, on core: MockCore) async -> DeliveryState? {
        try? await core.favorite(id: id).summary.delivery
    }

    // MARK: Device identity

    func testDeviceIdentity() {
        // Case: two new cores.
        // Expected: the given name and kind; a 32-character lowercase hex id that differs between devices.
        let a = MockCore(deviceName: "MacBook", kind: .mac), b = MockCore(deviceName: "iPhone", kind: .iphone)
        XCTAssertEqual(a.deviceName, "MacBook")
        XCTAssertEqual(a.deviceKind, .mac)
        XCTAssertEqual(b.deviceKind, .iphone)
        XCTAssertEqual(a.deviceId.count, 32)
        XCTAssertTrue(a.deviceId.allSatisfy { "0123456789abcdef".contains($0) })
        XCTAssertNotEqual(a.deviceId, b.deviceId)
    }

    // MARK: Group state

    func testGroupStateOfASingleDevice() async throws {
        // Case: a seeded Mac in a group with no other device.
        // Expected: in a group, one member (this device, online, "This device", 8 favorites), no
        // password nudge, not removed, no person name, not a team.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let g = try await core.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.passwordChangeRecommended)
        XCTAssertFalse(g.removedFromGroup)
        XCTAssertNil(g.myPersonName)
        XCTAssertFalse(g.isTeam)
        XCTAssertEqual(g.members, [DeviceInfo(id: core.deviceId, name: "MacBook", kind: .mac, isThisDevice: true, online: true,
                                              status: "This device", favoriteCount: 8, statusCode: .thisDevice)])
    }

    func testDeviceWithoutAGroup() async throws {
        // Case: a device that has not set up sync.
        // Expected: hasGroup false, sync phase "noGroup" with no peers, and no password to reveal.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: false)
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertEqual(g.members.map(\.isThisDevice), [true])
        let status = await core.syncStatus()
        XCTAssertEqual(status, SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0))
        let password = try await core.revealPassword()
        XCTAssertNil(password, "no group, so no group password")
    }

    func testCreateGroupPasswordRules() async throws {
        // Case: create a group with passwords of 0, 9 and 10 characters, and a 10-character one in CJK.
        // Expected: fewer than 10 characters → invalid("Use at least 10 characters.") and still no
        // group; 10 → the group exists and the password can be revealed.
        let core = MockCore(deviceName: "Mac", kind: .mac, hasGroup: false)
        for short in ["", "short", "123456789"] {
            await assertThrows(.invalid("Use at least 10 characters."), "\"\(short)\"") { try await core.createGroup(password: short, personName: nil) }
        }
        var g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
        try await core.createGroup(password: "1234567890", personName: "Wen")
        g = try await core.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertEqual(g.myPersonName, "Wen")
        var revealed = try await core.revealPassword()
        XCTAssertEqual(revealed, "1234567890")
        let other = MockCore(deviceName: "Mac", kind: .mac, hasGroup: false)
        try await other.createGroup(password: "一二三四五六七八九十")
        revealed = try await other.revealPassword()
        XCTAssertEqual(revealed, "一二三四五六七八九十", "10 characters, counted as characters")
        let otherName = try await other.groupState().myPersonName
        XCTAssertNil(otherName, "the one-argument form sets no person name")
    }

    func testChangePassword() async throws {
        // Case: change the group password to a short one, then to a valid one.
        // Expected: short → invalid("Use at least 10 characters.") and the old password stays;
        // valid → the new password is revealed.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        await assertThrows(.invalid("Use at least 10 characters.")) { try await core.changePassword("too-short") }
        var revealed = try await core.revealPassword()
        XCTAssertEqual(revealed, "harbor-maple-71")
        try await core.changePassword("sunny-kite-48")
        revealed = try await core.revealPassword()
        XCTAssertEqual(revealed, "sunny-kite-48")
    }

    func testPersonNameAndDeviceCode() async throws {
        // Case: set the person name; ask for an "Add my device" code.
        // Expected: the name shows in the group state; the demo code is "K7Q2-M9XD" (4-4, no look-alike characters).
        let core = MockCore(deviceName: "Mac", kind: .mac)
        try await core.setPersonName("文")
        let name = try await core.groupState().myPersonName
        XCTAssertEqual(name, "文")
        let code = try await core.newDeviceCode()
        XCTAssertEqual(code, "K7Q2-M9XD")
        XCTAssertEqual(MockCore.demoDeviceCode, "K7Q2-M9XD")
    }

    func testRenameThisDeviceRenames() async throws {
        // Case: rename this device to "Studio Mac".
        // Expected: the group state lists this device under the new name.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        try await core.renameThisDevice("Studio Mac")
        let name = try await core.groupState().members.first?.name
        // Fixed: MockCore keeps the name in a private var behind the same read-only `deviceName`.
        XCTAssertEqual(name, "Studio Mac")
    }

    // MARK: Joining

    func testJoinWithWrongPasswordCountsDownThenLocks() async throws {
        // Case: (TC31/TC32) type a wrong password six times, then the right one.
        // Expected: wrongPassword with 4, 3, 2, 1 tries left, then tooManyAttempts(300 s) for the 5th
        // and 6th; the device is still not in a group. (MockCore then lets the right password in; the
        // real core enforces the wait.)
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        defer { withExtendedLifetime(mac) {} }   // the link is weak
        let expected: [CoreError] = [.wrongPassword(attemptsLeft: 4), .wrongPassword(attemptsLeft: 3), .wrongPassword(attemptsLeft: 2),
                                     .wrongPassword(attemptsLeft: 1), .tooManyAttempts(retryAfterSeconds: 300), .tooManyAttempts(retryAfterSeconds: 300)]
        for (i, error) in expected.enumerated() {
            await assertThrows(error, "attempt \(i + 1)") { try await phone.join(endpoint: self.macEndpoint, password: "not-the-password", as: .newPerson(name: nil)) }
        }
        let g = try await phone.groupState()
        XCTAssertFalse(g.hasGroup)
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: nil))
        let joined = try await phone.groupState().hasGroup
        XCTAssertTrue(joined)
    }

    func testJoinAsANewPersonMergesTheLibrary() async throws {
        // Case: (TC42) an empty iPhone joins a Mac that has 7 favorites, 1 item in Recently Deleted and 4 collections.
        // Expected: the iPhone is in the group as "Wen" and knows the password it typed; it has the
        // 7 favorites, the deleted item is in its Recently Deleted too (not resurrected), and the 4
        // collections came along; events: membersChanged then libraryChanged.
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        try await mac.delete(ids: [seedId(8)])
        let log = EventLog(phone)
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: "Wen"))
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertFalse(g.removedFromGroup)
        XCTAssertEqual(g.myPersonName, "Wen")
        let revealed = try await phone.revealPassword()
        XCTAssertEqual(revealed, "harbor-maple-71")
        let favorites = try await phone.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(Set(favorites), Set((1...7).map(seedId)))
        let trash = try await phone.trash().map(\.id)
        XCTAssertEqual(trash, [seedId(8)])
        let collections = try await phone.collections().map(\.name)
        XCTAssertEqual(collections, ["Product images", "Quick replies", "Sales kit", "Snippets"])
        let events = await log.settled(atLeast: 2)
        XCTAssertEqual(events.filter { $0 == .membersChanged || $0 == .libraryChanged }.suffix(2), [.membersChanged, .libraryChanged])
        let members = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(members, ["MacBook", "iPhone"])
    }

    func testJoinKeepsWhatTheJoiningDeviceAlreadyHas() async throws {
        // Case: an iPhone with one own note joins the seeded Mac.
        // Expected: it keeps its note and gains the Mac's 8 favorites (9 in total).
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        defer { withExtendedLifetime(mac) {} }   // the link is weak
        let own = try await phone.createText(title: "Mine", body: "from the phone", kind: .text, collectionId: nil)
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: nil))
        let ids = try await phone.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(ids.count, 9)
        XCTAssertTrue(ids.contains(own))
    }

    func testJoinAsMyDeviceNeedsTheCodeTheOtherDeviceShows() async throws {
        // Case: join as "another of my devices" with a wrong code, then with the right code typed in
        // lower case with a space instead of the dash.
        // Expected: wrong code → wrongDeviceCode and still no group; right code in any spelling → joined.
        let (mac, phone) = pair(phoneSeeded: false, phoneInGroup: false)
        defer { withExtendedLifetime(mac) {} }   // the link is weak
        await assertThrows(.wrongDeviceCode) { try await phone.join(endpoint: self.macEndpoint, password: "harbor-maple-71", as: .myDevice(code: "AAAA-BBBB")) }
        var g = try await phone.groupState()
        XCTAssertFalse(g.hasGroup)
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .myDevice(code: " k7q2 m9xd "))
        g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertNil(g.myPersonName)
    }

    func testJoinWithoutALinkedPeerUsesTheDemoPassword() async throws {
        // Case: a lone mock joins (UI demos without a simulated Mac) with the demo password.
        // Expected: joined; the library is unchanged (nothing to merge).
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: false)
        try await phone.join(endpoint: macEndpoint, password: "harbor-maple-71", as: .newPerson(name: "Ann"))
        let g = try await phone.groupState()
        XCTAssertTrue(g.hasGroup)
        XCTAssertEqual(g.myPersonName, "Ann")
        let count = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 8)
    }

    // MARK: Removing a member

    func testRemoveMember() async throws {
        // Case: (TC18, TC33) the Mac removes the iPhone.
        // Expected: on the Mac the iPhone is no longer a member and a password change is recommended;
        // the iPhone learns it was removed (removedFromGroup, no group, phase noGroup) and keeps its
        // favorites; events: Mac membersChanged + syncStatusChanged, iPhone removedFromGroup + membersChanged.
        let (mac, phone) = pair()
        let macLog = EventLog(mac), phoneLog = EventLog(phone)
        try await mac.removeMember(deviceId: phone.deviceId)
        let macState = try await mac.groupState()
        XCTAssertTrue(macState.hasGroup)
        XCTAssertTrue(macState.passwordChangeRecommended)
        XCTAssertEqual(macState.members.map(\.name), ["MacBook"])
        let phoneState = try await phone.groupState()
        XCTAssertFalse(phoneState.hasGroup)
        XCTAssertTrue(phoneState.removedFromGroup)
        let phoneStatus = await phone.syncStatus()
        XCTAssertEqual(phoneStatus.phase, .noGroup)
        let kept = try await phone.favorites(FavoriteQuery()).count
        XCTAssertEqual(kept, 8)
        let macEvents = await macLog.settled(atLeast: 2)
        XCTAssertEqual(macEvents, [.membersChanged, .syncStatusChanged])
        let phoneEvents = await phoneLog.settled(atLeast: 2)
        XCTAssertEqual(phoneEvents, [.removedFromGroup, .membersChanged])
    }

    func testRemovedDeviceGetsNothingMore() async throws {
        // Case: (TC18) after the Mac removed the iPhone, a new note is saved on the Mac and one on the iPhone.
        // Expected: neither note reaches the other device; both stay "only here".
        let (mac, phone) = pair()
        try await mac.removeMember(deviceId: phone.deviceId)
        let onMac = try await mac.createText(title: "After removal", body: "secret", kind: .text, collectionId: nil)
        let onPhone = try await phone.createText(title: "Phone note", body: "local", kind: .text, collectionId: nil)
        let leaked = await eventually(timeout: 0.3) { (try? await phone.favorite(id: onMac)) != nil }
        XCTAssertFalse(leaked, "the removed iPhone must not receive the Mac's new note")
        let back = await eventually(timeout: 0.1) { (try? await mac.favorite(id: onPhone)) != nil }
        XCTAssertFalse(back)
        let macDelivery = await delivery(onMac, on: mac)
        XCTAssertEqual(macDelivery, .onlyHere)
        let phoneDelivery = await delivery(onPhone, on: phone)
        XCTAssertEqual(phoneDelivery, .onlyHere)
    }

    func testPasswordChangeClearsTheNudgeAndRejoinNeedsTheNewPassword() async throws {
        // Case: (TC33) the Mac removes the iPhone and changes the password; the iPhone tries the old
        // password, then the new one.
        // Expected: the nudge is cleared; old password → wrongPassword(4 tries left); new password →
        // back in the group and listed on the Mac again.
        let (mac, phone) = pair()
        try await mac.removeMember(deviceId: phone.deviceId)
        try await mac.changePassword("sunny-kite-48")
        let nudge = try await mac.groupState().passwordChangeRecommended
        XCTAssertFalse(nudge)
        await assertThrows(.wrongPassword(attemptsLeft: 4)) { try await phone.join(endpoint: self.macEndpoint, password: "harbor-maple-71", as: .newPerson(name: nil)) }
        try await phone.join(endpoint: macEndpoint, password: "sunny-kite-48", as: .newPerson(name: nil))
        let phoneState = try await phone.groupState()
        XCTAssertTrue(phoneState.hasGroup)
        XCTAssertFalse(phoneState.removedFromGroup)
        let members = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(members, ["MacBook", "iPhone"])
    }

    func testRemoveMemberWithAnUnknownIdIsNotFound() async throws {
        // Case: remove a device id that is not a member (linked pair, and a device with no peer);
        // remove this device itself.
        // Expected: unknown → CoreError.notFound, nobody is removed and no nudge appears; removing
        // this device does nothing (MockCore keeps this silent; the real core refuses it).
        let (mac, phone) = pair()
        await assertThrows(.notFound) { try await mac.removeMember(deviceId: "no-such-device") }
        let solo = MockCore(deviceName: "Mac", kind: .mac)
        await assertThrows(.notFound) { try await solo.removeMember(deviceId: "no-such-device") }
        try await mac.removeMember(deviceId: mac.deviceId)
        let g = try await mac.groupState()
        XCTAssertFalse(g.passwordChangeRecommended)
        XCTAssertEqual(g.members.count, 2)
        let phoneRemoved = try await phone.groupState().removedFromGroup
        XCTAssertFalse(phoneRemoved)
    }

    // MARK: Sync status and discovery

    func testSyncStatusPhases() async throws {
        // Case: a device in a group with no linked peer, in each state.
        // Expected: per row: Wi-Fi + running → idle; paused → paused (also when off Wi-Fi: paused
        // wins); off the network → "offline" on a Mac, "waitingForWiFi" on iPhone and iPad.
        // The mock always reports one peer in a group.
        let table: [(label: String, kind: DeviceKind, network: Bool, paused: Bool, phase: SyncPhase)] = [
            ("mac online", .mac, true, false, .idle), ("mac paused", .mac, true, true, .paused), ("mac off network", .mac, false, false, .offline),
            ("mac paused off network", .mac, false, true, .paused),
            ("iphone online", .iphone, true, false, .idle), ("iphone off wifi", .iphone, false, false, .waitingForWiFi),
            ("iphone paused", .iphone, true, true, .paused), ("ipad off wifi", .ipad, false, false, .waitingForWiFi),
        ]
        for row in table {
            let core = MockCore(deviceName: "D", kind: row.kind)
            await core.setNetworkAllowed(row.network)
            var s = await core.settings()
            s.syncPaused = row.paused
            try await core.updateSettings(s)
            let status = await core.syncStatus()
            XCTAssertEqual(status, SyncStatus(phase: row.phase, onlinePeers: 0, totalPeers: 1, pendingChanges: 0), row.label)
        }
    }

    func testSyncStatusOfALinkedPair() async throws {
        // Case: Mac and iPhone linked and on Wi-Fi; then the iPhone leaves Wi-Fi.
        // Expected: both idle with 1 of 1 peers online; afterwards the Mac sees 0 of 1 online and
        // lists the iPhone as "Off Wi-Fi · catches up when it is back"; the iPhone waits for Wi-Fi.
        let (mac, phone) = pair()
        var macStatus = await mac.syncStatus()
        XCTAssertEqual(macStatus, SyncStatus(phase: .idle, onlinePeers: 1, totalPeers: 1, pendingChanges: 0))
        var other = try await mac.groupState().members.last
        XCTAssertEqual(other, DeviceInfo(id: phone.deviceId, name: "iPhone", kind: .iphone, isThisDevice: false, online: true,
                                         status: "Nearby · up to date", favoriteCount: nil, statusCode: .upToDate))
        await phone.setNetworkAllowed(false)
        macStatus = await mac.syncStatus()
        XCTAssertEqual(macStatus, SyncStatus(phase: .idle, onlinePeers: 0, totalPeers: 1, pendingChanges: 0))
        other = try await mac.groupState().members.last
        XCTAssertEqual(other?.online, false)
        XCTAssertEqual(other?.status, "Off Wi-Fi · catches up when it is back")
        XCTAssertEqual(other?.statusCode, .waitingForNetwork)
        let phoneStatus = await phone.syncStatus()
        XCTAssertEqual(phoneStatus.phase, .waitingForWiFi)
    }

    func testDiscoveryInfo() async throws {
        // Case: what to advertise while sync is allowed, off the network, and paused.
        // Expected: allowed → "_localpocket._tcp", instance "LocalPocket-" + first 6 id characters,
        // port 47600, TXT v=1; off the network → nil; paused → nil; allowed again → advertised again.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        var info = await core.discoveryInfo()
        XCTAssertEqual(info, DiscoveryInfo(serviceType: "_localpocket._tcp", instanceName: "LocalPocket-\(core.deviceId.prefix(6))", port: 47_600, txt: ["v": "1"]))
        await core.setNetworkAllowed(false)
        info = await core.discoveryInfo()
        XCTAssertNil(info, "off the network")
        await core.setNetworkAllowed(true)
        var s = await core.settings()
        s.syncPaused = true
        try await core.updateSettings(s)
        info = await core.discoveryInfo()
        XCTAssertNil(info, "sync paused")
        s.syncPaused = false
        try await core.updateSettings(s)
        info = await core.discoveryInfo()
        XCTAssertEqual(info?.port, 47_600)
    }

    func testSettingsRoundTrip() async throws {
        // Case: read the default settings, change every field, read again.
        // Expected: defaults first; then exactly what was saved.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let defaults = await core.settings()
        XCTAssertEqual(defaults, Settings())
        let changed = Settings(historyEnabled: false, historyRetentionDays: 0, historyCacheLimitMB: 2048, skipConcealed: false,
                               excludedApps: ["com.example.bank"], phoneAutoDownloadMB: -1, checkClipboardOnOpen: false, syncPaused: true,
                               clipboardSync: false, clipFileMinutes: 60)
        try await core.updateSettings(changed)
        let stored = await core.settings()
        XCTAssertEqual(stored, changed)
    }

    func testCallsWithoutEffectInTheMock() async throws {
        // Case: peersChanged, setForeground, addPeer, runMaintenance and syncNow on a single device.
        // Expected: none of them changes the library, the group or the sync status.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let before = try await core.counts()
        await core.peersChanged([macEndpoint])
        await core.setForeground(false)
        await core.setForeground(true)
        try await core.addPeer(host: "10.0.0.5", port: 47_600)
        try await core.runMaintenance()
        await core.syncNow()
        let after = try await core.counts()
        XCTAssertEqual(after, before)
        let members = try await core.groupState().members.count
        XCTAssertEqual(members, 1)
        let status = await core.syncStatus()
        XCTAssertEqual(status.phase, .idle)
    }

    // MARK: Linked devices

    func testNewFavoriteReachesTheOtherDevice() async throws {
        // Case: (TC13 happy path) save a note on the Mac while both devices are on Wi-Fi.
        // Expected: the Mac shows "sending" at once and "synced" after delivery; the iPhone has the same
        // note (same id, title, body, origin "MacBook", state synced) and announces it with itemArrived;
        // the Mac's detail lists the iPhone as "Up to date".
        let (mac, phone) = pair()
        mac.syncDelay = .milliseconds(150)   // long enough to observe "sending"
        let phoneLog = EventLog(phone), macLog = EventLog(mac)
        let id = try await mac.createText(title: "From the Mac", body: "Hello", kind: .text, collectionId: nil)
        let first = await delivery(id, on: mac)
        XCTAssertEqual(first, .sending)
        let got = await arrived(id, on: phone)
        XCTAssertTrue(got)
        let synced = await eventually { await self.delivery(id, on: mac) == .synced }
        XCTAssertTrue(synced)
        let onPhone = try await phone.favorite(id: id)
        XCTAssertEqual(onPhone.summary.title, "From the Mac")
        XCTAssertEqual(onPhone.body, "Hello")
        XCTAssertEqual(onPhone.originDeviceName, "MacBook")
        XCTAssertEqual(onPhone.summary.delivery, .synced)
        let onMac = try await mac.favorite(id: id)
        XCTAssertEqual(onMac.deliveries.map(\.deviceName), ["MacBook", "iPhone"])
        XCTAssertEqual(onMac.deliveries.last, DeviceDelivery(deviceId: phone.deviceId, deviceName: "iPhone", deviceKind: .iphone, isThisDevice: false,
                                                             status: "Up to date", ok: true, code: .upToDate))
        let phoneEvents = await phoneLog.settled(atLeast: 2)
        XCTAssertEqual(phoneEvents, [.itemArrived(id: id, title: "From the Mac", fromDevice: "MacBook"), .libraryChanged])
        let macEvents = await macLog.settled(atLeast: 5)
        XCTAssertEqual(macEvents, [.libraryChanged, .libraryChanged, .syncStatusChanged, .libraryChanged, .syncStatusChanged])
    }

    func testOfflineChangesQueueAndCatchUp() async throws {
        // Case: (TC13, TC40) the iPhone is off Wi-Fi, saves a note, then comes back.
        // Expected: while off: the note is "waiting", the detail says "Waiting for Wi-Fi" for the Mac,
        // 1 pending change, phase waitingForWiFi, and the Mac does not have it; after Wi-Fi returns
        // the Mac gets it and the note is "synced" with nothing pending.
        let (mac, phone) = pair()
        await phone.setNetworkAllowed(false)
        let id = try await phone.createText(title: "Offline note", body: "written on the train", kind: .text, collectionId: nil)
        let waiting = await delivery(id, on: phone)
        XCTAssertEqual(waiting, .waiting)
        let line = try await phone.favorite(id: id).deliveries.last
        XCTAssertEqual(line?.code, .waitingForWiFi)
        XCTAssertEqual(line?.status, "Waiting for Wi-Fi")
        XCTAssertEqual(line?.ok, false)
        var status = await phone.syncStatus()
        XCTAssertEqual(status, SyncStatus(phase: .waitingForWiFi, onlinePeers: 0, totalPeers: 1, pendingChanges: 1))
        let early = await eventually(timeout: 0.2) { (try? await mac.favorite(id: id)) != nil }
        XCTAssertFalse(early, "nothing is sent while off Wi-Fi")
        await phone.setNetworkAllowed(true)
        let got = await arrived(id, on: mac)
        XCTAssertTrue(got)
        let synced = await eventually { await self.delivery(id, on: phone) == .synced }
        XCTAssertTrue(synced)
        status = await phone.syncStatus()
        XCTAssertEqual(status, SyncStatus(phase: .idle, onlinePeers: 1, totalPeers: 1, pendingChanges: 0))
    }

    func testChangesWaitWhileTheOtherDeviceIsAway() async throws {
        // Case: the iPhone is off Wi-Fi; a note is saved on the Mac (which is online); the iPhone returns.
        // Expected: on the Mac the note waits and 1 change is pending; when the iPhone is back it arrives.
        let (mac, phone) = pair()
        await phone.setNetworkAllowed(false)
        let id = try await mac.createText(title: "For later", body: "x", kind: .text, collectionId: nil)
        let waiting = await delivery(id, on: mac)
        XCTAssertEqual(waiting, .waiting)
        let pending = await mac.syncStatus().pendingChanges
        XCTAssertEqual(pending, 1)
        await phone.setNetworkAllowed(true)
        let got = await arrived(id, on: phone)
        XCTAssertTrue(got)
    }

    func testPausedSyncQueuesUntilResumed() async throws {
        // Case: sync is paused on the Mac; a note is saved; "Sync now" is pressed; then sync is resumed.
        // Expected: paused → the note waits, phase paused with 1 pending, and "Sync now" does not send it;
        // resumed → the iPhone gets it.
        let (mac, phone) = pair()
        var s = await mac.settings()
        s.syncPaused = true
        try await mac.updateSettings(s)
        let id = try await mac.createText(title: "Paused", body: "x", kind: .text, collectionId: nil)
        await mac.syncNow()
        let status = await mac.syncStatus()
        XCTAssertEqual(status, SyncStatus(phase: .paused, onlinePeers: 0, totalPeers: 1, pendingChanges: 1))
        let waiting = await delivery(id, on: mac)
        XCTAssertEqual(waiting, .waiting)
        let early = await eventually(timeout: 0.2) { (try? await phone.favorite(id: id)) != nil }
        XCTAssertFalse(early)
        s.syncPaused = false
        try await mac.updateSettings(s)
        let got = await arrived(id, on: phone)
        XCTAssertTrue(got)
    }

    func testLeavingWiFiTurnsSendingIntoWaiting() async throws {
        // Case: a note is being sent (slow link) when the Mac goes off the network.
        // Expected: its state changes from "sending" to "waiting" at once.
        let (mac, phone) = pair()
        defer { withExtendedLifetime(phone) {} }   // the link is weak
        mac.syncDelay = .milliseconds(400)
        let id = try await mac.createText(title: "Slow", body: "x", kind: .text, collectionId: nil)
        let sending = await delivery(id, on: mac)
        XCTAssertEqual(sending, .sending)
        await mac.setNetworkAllowed(false)
        let waiting = await delivery(id, on: mac)
        XCTAssertEqual(waiting, .waiting)
    }

    func testEditsDeletesAndRestoresReplicate() async throws {
        // Case: (TC28, TC37) on the Mac: rename + pin + tag + move favorite 8, delete favorite 7, then restore it.
        // Expected: the iPhone shows the same title, pin, tags and collection; 7 appears in its
        // Recently Deleted and comes back after the restore.
        let (mac, phone) = pair()
        try await mac.update(id: seedId(8), title: "Deploy (prod)", body: nil, notes: "careful")
        try await mac.setPinned(id: seedId(8), pinned: true)
        try await mac.setTags(id: seedId(8), tags: ["ops", "prod"])
        try await mac.move(ids: [seedId(8)], toCollection: SeedCollection.sales)
        let edited = await eventually {
            guard let d = try? await phone.favorite(id: seedId(8)) else { return false }
            return d.summary.title == "Deploy (prod)" && d.summary.pinned && d.tags == ["ops", "prod"] && d.summary.collectionId == SeedCollection.sales && d.notes == "careful"
        }
        XCTAssertTrue(edited, "edits made on the Mac must show on the iPhone")
        try await mac.delete(ids: [seedId(7)])
        let deleted = await eventually { (try? await phone.trash().map(\.id)) == [seedId(7)] }
        XCTAssertTrue(deleted)
        try await mac.restore(ids: [seedId(7)])
        let restored = await eventually { (try? await phone.trash().isEmpty) == true }
        XCTAssertTrue(restored)
        let listed = try await phone.favorites(FavoriteQuery()).map(\.id).contains(seedId(7))
        XCTAssertTrue(listed)
    }

    func testPurgeReplicates() async throws {
        // Case: (TC38) favorite 4 is deleted and then purged on the iPhone.
        // Expected: it disappears for good on the Mac as well (opening it → notFound).
        let (mac, phone) = pair()
        try await phone.delete(ids: [seedId(4)])
        try await phone.purge(ids: [seedId(4)])
        let gone = await eventually {
            do { _ = try await mac.favorite(id: seedId(4)); return false } catch { return (error as? CoreError) == .notFound }
        }
        XCTAssertTrue(gone)
        let macTrash = try await mac.trash()
        XCTAssertEqual(macTrash, [])
    }

    func testCollectionChangesReplicate() async throws {
        // Case: on the Mac: create "Recipes", rename it to "Family recipes", share it with the team,
        // then delete "Snippets" keeping its favorite.
        // Expected: the iPhone lists "Family recipes" as a Team collection, has no "Snippets", and
        // favorite 8 is in Unsorted there.
        let (mac, phone) = pair()
        let id = try await mac.createCollection(name: "Recipes", parentId: nil)
        try await mac.renameCollection(id: id, name: "Family recipes")
        try await mac.setCollectionTeam(id: id, team: true)
        try await mac.deleteCollection(id: SeedCollection.snippets, deleteContents: false)
        let done = await eventually {
            guard let list = try? await phone.collections(), let c = list.first(where: { $0.id == id }) else { return false }
            return c.name == "Family recipes" && c.team && !list.contains { $0.id == SeedCollection.snippets }
        }
        XCTAssertTrue(done)
        let moved = await eventually { (try? await phone.favorite(id: seedId(8)).summary.collectionId) == .some(nil) }
        XCTAssertTrue(moved)
        let names = try await phone.collections().map(\.name)
        XCTAssertEqual(names, ["Family recipes", "Product images", "Quick replies", "Sales kit"])
    }

    func testRapidChangesArriveInTheOrderTheyWereMade() async throws {
        // Case: on the Mac, 40 times in a row: create a collection and rename it twice straight away
        // (three changes within the sync delay); then a note is created and immediately renamed and pinned.
        // Expected: the iPhone ends with every collection under its last name ("final N") and the note
        // with its last title, pinned: later changes never overtake earlier ones.
        let (mac, phone) = pair()
        var ids: [String] = []
        for i in 0..<40 {
            let id = try await mac.createCollection(name: "new \(i)", parentId: nil)
            try await mac.renameCollection(id: id, name: "draft \(i)")
            try await mac.renameCollection(id: id, name: "final \(i)")
            ids.append(id)
        }
        let note = try await mac.createText(title: "first title", body: "b", kind: .text, collectionId: nil)
        try await mac.update(id: note, title: "last title", body: nil, notes: nil)
        try await mac.setPinned(id: note, pinned: true)
        let marker = try await mac.createText(title: "marker", body: "sent last", kind: .text, collectionId: nil)
        let delivered = await arrived(marker, on: phone)
        XCTAssertTrue(delivered)
        let names = Dictionary(uniqueKeysWithValues: try await phone.collections().map { ($0.id, $0.name) })
        for (i, id) in ids.enumerated() { XCTAssertEqual(names[id], "final \(i)", "collection \(i)") }
        let onPhone = try await phone.favorite(id: note).summary
        XCTAssertEqual(onPhone.title, "last title")
        XCTAssertTrue(onPhone.pinned)
    }

    func testHistoryIsNeverSynced() async throws {
        // Case: (TC09, TC27) a clip is copied on the Mac, then a note is saved and delivered.
        // Expected: the iPhone has the note but its history still holds only its own single clip.
        let (mac, phone) = pair()
        let clip = try await mac.recordClip(NewClip(content: .text("copied on the Mac only"), sourceApp: "Notes"))
        XCTAssertNotNil(clip)
        let id = try await mac.createText(title: "Marker", body: "x", kind: .text, collectionId: nil)
        let got = await arrived(id, on: phone)
        XCTAssertTrue(got)
        let phoneHistory = try await phone.history(search: "").map(\.text)
        XCTAssertEqual(phoneHistory, ["Can you send me the price list?"])
        let macHistory = try await mac.history(search: "").count
        XCTAssertEqual(macHistory, 7)
    }

    func testPhoneKeepsLargeFilesOnDemand() async throws {
        // Case: (TC39) files saved on the Mac arrive on the iPhone under different auto-download limits.
        // Expected: per row (limit, size → state on the iPhone): limit 20 MB: exactly 20 MiB → local,
        // one byte more → remote; "always" (-1): 21 MiB → local; limit 0: a 5-byte file → remote.
        // A text favorite is never a file (state none); on the Mac every file stays local.
        let (mac, phone) = pair()
        let mib = 1_048_576
        let table: [(label: String, limit: Int, bytes: Int, state: AssetLocalState)] = [
            ("20 MiB at limit 20", 20, 20 * mib, .local), ("20 MiB + 1 at limit 20", 20, 20 * mib + 1, .remote),
            ("21 MiB at always", -1, 21 * mib, .local), ("5 bytes at limit 0", 0, 5, .remote),
        ]
        for (i, row) in table.enumerated() {
            var s = await phone.settings()
            s.phoneAutoDownloadMB = row.limit
            try await phone.updateSettings(s)
            let file = try makeFile(in: tmp, named: "file-\(i).bin", bytes: row.bytes)
            let r = try await mac.importFile(at: file, title: nil, collectionId: nil)
            let got = await arrived(r.favoriteId, on: phone)
            XCTAssertTrue(got, row.label)
            let state = try await phone.favorite(id: r.favoriteId).summary.localState
            XCTAssertEqual(state, row.state, row.label)
            let onMac = try await mac.favorite(id: r.favoriteId).summary.localState
            XCTAssertEqual(onMac, .local, row.label)
        }
        let text = try await mac.createText(title: "T", body: String(repeating: "x", count: 100), kind: .text, collectionId: nil)
        let got = await arrived(text, on: phone)
        XCTAssertTrue(got)
        let state = try await phone.favorite(id: text).summary.localState
        XCTAssertEqual(state, AssetLocalState.none)
    }

    // MARK: Conflicts

    func testResolveConflictKeepingOneVersion() async throws {
        // Case: (TC15) the seeded conflict on favorite 5 is resolved with version a on one core and with b on another.
        // Expected: the body and subtitle become that version's text, the conflict is gone and the
        // state is "synced".
        let a = "Orders ship within 2 business days. You will get a tracking link by email."
        let b = "Orders ship within 1–2 business days, and express delivery is available."
        for (choice, text) in [(ConflictChoice.a, a), (ConflictChoice.b, b)] {
            let core = MockCore(deviceName: "MacBook", kind: .mac)
            try await core.resolveConflict(favoriteId: seedId(5), choice: choice)
            let d = try await core.favorite(id: seedId(5))
            XCTAssertNil(d.conflict, "\(choice)")
            XCTAssertEqual(d.body, text, "\(choice)")
            XCTAssertEqual(d.summary.subtitle, text, "\(choice)")
            XCTAssertEqual(d.summary.delivery, .synced, "\(choice)")
            let total = try await core.favorites(FavoriteQuery()).count
            XCTAssertEqual(total, 8, "\(choice)")
        }
    }

    func testResolveConflictKeepingBoth() async throws {
        // Case: (TC15) resolve the seeded conflict with "keep both".
        // Expected: favorite 5 keeps version a; a new text favorite "Reply: shipping times (iPhone version)"
        // with version b appears in the same collection; 9 favorites in total; no conflict left.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        try await core.resolveConflict(favoriteId: seedId(5), choice: .keepBoth)
        let original = try await core.favorite(id: seedId(5))
        XCTAssertNil(original.conflict)
        XCTAssertEqual(original.body, "Orders ship within 2 business days. You will get a tracking link by email.")
        let all = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(all.count, 9)
        let copy = try XCTUnwrap(all.first { $0.title == "Reply: shipping times (iPhone version)" })
        XCTAssertEqual(copy.kind, .text)
        XCTAssertEqual(copy.collectionId, SeedCollection.replies)
        let copyBody = try await core.favorite(id: copy.id).body
        XCTAssertEqual(copyBody, "Orders ship within 1–2 business days, and express delivery is available.")
    }

    func testResolveConflictWithoutAConflictDoesNothing() async throws {
        // Case: "resolve" a favorite that has no conflict, and an unknown id.
        // Expected: nothing changes: same body, same count, and no event is emitted.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let log = EventLog(core)
        try await core.resolveConflict(favoriteId: seedId(1), choice: .b)
        try await core.resolveConflict(favoriteId: "no-such-id", choice: .a)
        try await core.setPinned(id: seedId(8), pinned: true)   // marker event
        let events = await log.settled(atLeast: 1)
        XCTAssertEqual(events, [.libraryChanged], "only the marker")
        let body = try await core.favorite(id: seedId(1)).body
        XCTAssertTrue(body?.hasPrefix("Northwind Studio designs") ?? false)
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 8)
    }

    func testResolvedConflictReachesTheOtherDevice() async throws {
        // Case: (TC15) both devices show the conflict on favorite 5; it is resolved with b on the Mac.
        // Expected: the iPhone's copy gets version b and its conflict is cleared.
        let (mac, phone) = pair()
        let before = try await phone.favorite(id: seedId(5)).conflict
        XCTAssertNotNil(before)
        try await mac.resolveConflict(favoriteId: seedId(5), choice: .b)
        let cleared = await eventually {
            guard let d = try? await phone.favorite(id: seedId(5)) else { return false }
            return d.conflict == nil && d.body == "Orders ship within 1–2 business days, and express delivery is available."
        }
        XCTAssertTrue(cleared)
    }

    // MARK: Events

    func testEventsOfEachCallOnASingleDevice() async throws {
        // Case: one call at a time on an unlinked, seeded Mac, each observed with a fresh subscription.
        // Expected: per row: exactly the listed events in that order: libraryChanged for library
        // calls (two for purge-after-delete and deleteCollection), historyChanged for clip calls,
        // both for favoriteFromHistory, membersChanged for group calls, syncStatusChanged +
        // libraryChanged for setNetworkAllowed, syncStatusChanged for updateSettings.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let file = try makeFile(in: tmp, named: "events.pdf", bytes: 3)
        let clipId = try await core.history(search: "")[1].id
        let collection = try await core.createCollection(name: "Events", parentId: nil)
        func check(_ label: String, _ expected: [CoreEvent], _ action: () async throws -> Void) async throws {
            let log = EventLog(core)
            try await action()
            let events = await log.settled(atLeast: expected.count)
            XCTAssertEqual(events, expected, label)
            log.cancel()
        }
        try await check("createText", [.libraryChanged]) { _ = try await core.createText(title: "e", body: "e", kind: .text, collectionId: nil) }
        try await check("importFile", [.libraryChanged]) { _ = try await core.importFile(at: file, title: nil, collectionId: nil) }
        try await check("update", [.libraryChanged]) { try await core.update(id: seedId(1), title: "x", body: nil, notes: nil) }
        try await check("setTags", [.libraryChanged]) { try await core.setTags(id: seedId(1), tags: ["x"]) }
        try await check("move", [.libraryChanged]) { try await core.move(ids: [seedId(1)], toCollection: nil) }
        try await check("setPinned", [.libraryChanged]) { try await core.setPinned(id: seedId(1), pinned: false) }
        try await check("delete", [.libraryChanged]) { try await core.delete(ids: [seedId(2)]) }
        try await check("restore", [.libraryChanged]) { try await core.restore(ids: [seedId(2)]) }
        try await check("purge", [.libraryChanged, .libraryChanged]) { try await core.delete(ids: [seedId(3)]); try await core.purge(ids: [seedId(3)]) }
        try await check("createCollection", [.libraryChanged]) { _ = try await core.createCollection(name: "More", parentId: nil) }
        try await check("renameCollection", [.libraryChanged]) { try await core.renameCollection(id: collection, name: "Renamed") }
        try await check("setCollectionTeam", [.libraryChanged]) { try await core.setCollectionTeam(id: collection, team: true) }
        try await check("deleteCollection", [.libraryChanged, .libraryChanged]) { try await core.deleteCollection(id: collection, deleteContents: false) }
        try await check("setKeepOffline off", [.libraryChanged]) { try await core.setKeepOffline(favoriteId: seedId(2), keep: false) }
        try await check("recordClip", [.historyChanged]) { _ = try await core.recordClip(NewClip(content: .text("event clip"), sourceApp: nil)) }
        try await check("recordClip repeat", [.historyChanged]) { _ = try await core.recordClip(NewClip(content: .text("event clip"), sourceApp: nil)) }
        try await check("favoriteFromHistory", [.libraryChanged, .historyChanged]) { _ = try await core.favoriteFromHistory(clipId: clipId) }
        try await check("setClipPinned", [.historyChanged]) { try await core.setClipPinned(id: clipId, pinned: true) }
        try await check("removeClips", [.historyChanged]) { try await core.removeClips(ids: [clipId]) }
        try await check("clearHistory", [.historyChanged]) { try await core.clearHistory() }
        try await check("createGroup", [.membersChanged]) { try await core.createGroup(password: "long-enough-pw", personName: nil) }
        try await check("setPersonName", [.membersChanged]) { try await core.setPersonName("Wen") }
        try await check("changePassword", [.membersChanged]) { try await core.changePassword("another-long-pw") }
        try await check("renameThisDevice", [.membersChanged]) { try await core.renameThisDevice("Mac 2") }
        try await check("setNetworkAllowed", [.syncStatusChanged, .libraryChanged]) { await core.setNetworkAllowed(false) }
        try await check("updateSettings", [.syncStatusChanged]) { try await core.updateSettings(Settings(syncPaused: true)) }
    }

    func testFailedCallsEmitNoEvents() async throws {
        // Case: calls that throw (blank body, unknown ids, short password, missing file).
        // Expected: no event from any of them; only the marker call at the end is reported.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let log = EventLog(core)
        _ = try? await core.createText(title: nil, body: "  ", kind: .text, collectionId: nil)
        _ = try? await core.update(id: "ghost", title: "x", body: nil, notes: nil)
        _ = try? await core.delete(ids: ["ghost"])
        _ = try? await core.createCollection(name: " ", parentId: nil)
        _ = try? await core.createGroup(password: "short", personName: nil)
        _ = try? await core.changePassword("short")
        _ = try? await core.importFile(at: tmp.appendingPathComponent("missing.bin"), title: nil, collectionId: nil)
        _ = try? await core.favoriteFromHistory(clipId: "ghost")
        _ = try? await core.setClipPinned(id: "ghost", pinned: true)
        try await core.setPersonName("marker")
        let events = await log.settled(atLeast: 1)
        XCTAssertEqual(events, [.membersChanged])
    }

    func testEverySubscriberGetsEveryEventAndCancellingStopsOne() async throws {
        // Case: two subscribers; one change; the first subscriber cancels; a second change.
        // Expected: both see the first change; only the second subscriber sees the second one.
        let core = MockCore(deviceName: "MacBook", kind: .mac)
        let first = EventLog(core), second = EventLog(core)
        try await core.setPersonName("one")
        let a = await first.settled(atLeast: 1), b = await second.settled(atLeast: 1)
        XCTAssertEqual(a, [.membersChanged])
        XCTAssertEqual(b, [.membersChanged])
        first.cancel()
        for _ in 0..<50 { await Task.yield() }
        try await core.clearHistory()
        let b2 = await second.settled(atLeast: 2)
        XCTAssertEqual(b2, [.membersChanged, .historyChanged])
        XCTAssertEqual(first.events, [.membersChanged], "a cancelled subscriber receives nothing more")
    }

    func testEventsAreDeliveredInTheOrderOfTheChanges() async throws {
        // Case: 30 alternating changes (history, library, members) made one after another.
        // Expected: 30 events in exactly that order.
        let core = MockCore(deviceName: "MacBook", kind: .mac, seed: false)
        let log = EventLog(core)
        var expected: [CoreEvent] = []
        for i in 0..<10 {
            _ = try await core.recordClip(NewClip(content: .text("clip \(i)"), sourceApp: nil))
            _ = try await core.createText(title: "n\(i)", body: "b", kind: .text, collectionId: nil)
            try await core.setPersonName("p\(i)")
            expected += [.historyChanged, .libraryChanged, .membersChanged]
        }
        let events = await log.settled(atLeast: 30)
        XCTAssertEqual(events, expected)
    }

    // MARK: Android and Windows peers

    func testSyncStatusOfAndroidAndWindowsDevices() async throws {
        // Case: an Android and a Windows MockCore, each on and off the network.
        // Expected: online → idle; off the network → Android waits for Wi-Fi (like iPhone), Windows is offline (like Mac).
        let table: [(String, DeviceKind, Bool, SyncPhase)] = [
            ("android online", .android, true, .idle), ("android off wifi", .android, false, .waitingForWiFi),
            ("windows online", .windows, true, .idle), ("windows off network", .windows, false, .offline),
        ]
        for (label, kind, network, phase) in table {
            let core = MockCore(deviceName: "D", kind: kind)
            await core.setNetworkAllowed(network)
            let status = await core.syncStatus()
            XCTAssertEqual(status.phase, phase, label)
        }
    }

    func testDiscoveryGateOfAndroidAndWindows() async {
        // Case: Android and Windows on the network, in the background and then in the foreground.
        // Expected: Windows advertises in the background (a computer, like Mac); Android only in the foreground (a phone).
        let win = MockCore(deviceName: "PC", kind: .windows)
        let android = MockCore(deviceName: "Pixel", kind: .android)
        await win.setForeground(false); await android.setForeground(false)
        let winBackground = await win.discoveryInfo() != nil
        let androidBackground = await android.discoveryInfo() != nil
        XCTAssertTrue(winBackground)
        XCTAssertFalse(androidBackground)
        await android.setForeground(true)
        let androidForeground = await android.discoveryInfo() != nil
        XCTAssertTrue(androidForeground)
    }

    func testMacLinkedWithAndroidAndWindowsListsTheirKinds() async throws {
        // Case: a Mac linked with an Android phone, and another Mac linked with a Windows PC.
        // Expected: the Mac's group lists the peer with kind .android / .windows and its name, online.
        for (kind, name) in [(DeviceKind.android, "Pixel 9"), (.windows, "Desk PC")] {
            let mac = MockCore(deviceName: "MacBook", kind: .mac, seed: false)
            let peer = MockCore(deviceName: name, kind: kind, seed: false)
            await peer.setForeground(true)
            MockCore.link(mac, peer)
            let other = try await mac.groupState().members.first { !$0.isThisDevice }
            XCTAssertEqual(other?.kind, kind, name)
            XCTAssertEqual(other?.name, name)
            XCTAssertEqual(other?.online, true, name)
        }
    }
}
