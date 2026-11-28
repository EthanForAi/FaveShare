import XCTest
@testable import LocalPocketKit

/// MockCore rules that follow the Rust core (lp-store library.rs, lp-node node.rs, lp-ffi types.rs)
/// and were not covered elsewhere: tag cleaning, tombstones of purged favorites and deleted
/// collections, blank collection filters, removeMember errors, the phone's background gate for
/// discovery, and a few remaining branches.
final class MockCoreParityTests: XCTestCase {
    private func seeded() -> MockCore { MockCore(deviceName: "MacBook", kind: .mac) }

    private func pair() -> (mac: MockCore, phone: MockCore) {
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        mac.syncDelay = .milliseconds(20)
        phone.syncDelay = .milliseconds(20)
        MockCore.link(mac, phone)
        return (mac, phone)
    }

    // MARK: Tags (core: library.rs clean_tags)

    func testCleanTagsTable() {
        // Case: user-typed tag lists, the same rows as the core's clean_tags_table.
        // Expected: trimmed, leading "#"s removed, empties dropped, exact duplicates dropped, input order kept.
        let rows: [(String, [String], [String])] = [
            ("empty list", [], []),
            ("plain", ["work", "home"], ["work", "home"]),
            ("order is kept, not sorted", ["zeta", "alpha"], ["zeta", "alpha"]),
            ("surrounding spaces", ["  work  ", "\thome\n"], ["work", "home"]),
            ("leading hash", ["#work"], ["work"]),
            ("several hashes and spaces", [" ## work "], ["work"]),
            ("hash inside is kept", ["c#", "a#b"], ["c#", "a#b"]),
            ("only a hash", ["#", " # ", ""], []),
            ("whitespace only", ["   ", "\t"], []),
            ("exact duplicates", ["a", "a", "b", "a"], ["a", "b"]),
            ("duplicate after cleaning", ["a", "#a", " a "], ["a"]),
            ("case is significant", ["Work", "work"], ["Work", "work"]),
            ("inner space is kept", ["to do"], ["to do"]),
            ("Chinese and emoji", ["#客户", "🔥", "客户"], ["客户", "🔥"]),
        ]
        for (label, input, expected) in rows {
            XCTAssertEqual(MockCore.cleanTags(input), expected, label)
        }
    }

    func testSetTagsStoresTheCleanedList() async throws {
        // Case: setTags with "#demo", "demo", " promo ", "" on favorite 1.
        // Expected: the stored tags are exactly ["demo", "promo"].
        let core = seeded()
        try await core.setTags(id: seedId(1), tags: ["#demo", "demo", " promo ", ""])
        let tags = try await core.favorite(id: seedId(1)).tags
        XCTAssertEqual(tags, ["demo", "promo"])
    }

    // MARK: Purged favorites keep a tombstone (core: purge_in, edit_in)

    func testCallsNamingAPurgedFavoriteAreNoOps() async throws {
        // Case: favorite 4 is deleted and purged; then delete, restore, purge, move, pin and tag
        // name it again (a stale list on another device).
        // Expected: none of them throws (the core still has the tombstone and changes nothing);
        // the favorite stays gone: not listed, not in Recently Deleted, opening it → notFound; 7 live favorites.
        let core = seeded()
        try await core.delete(ids: [seedId(4)])
        try await core.purge(ids: [seedId(4)])
        try await core.delete(ids: [seedId(4)])
        try await core.restore(ids: [seedId(4)])
        try await core.purge(ids: [seedId(4)])
        try await core.move(ids: [seedId(4)], toCollection: SeedCollection.sales)
        try await core.setPinned(id: seedId(4), pinned: true)
        try await core.setTags(id: seedId(4), tags: ["x"])
        let trash = try await core.trash()
        XCTAssertEqual(trash, [])
        let ids = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(ids.count, 7)
        XCTAssertFalse(ids.contains(seedId(4)))
        await assertThrows(.notFound) { try await core.favorite(id: seedId(4)) }
    }

    func testEditingOrKeepingOfflineAPurgedFavoriteIsNotFound() async throws {
        // Case: favorite 4 is purged; then update its title, and turn on Keep offline.
        // Expected: CoreError.notFound for both (the core's update refuses a purged record).
        let core = seeded()
        try await core.delete(ids: [seedId(4)])
        try await core.purge(ids: [seedId(4)])
        await assertThrows(.notFound, "update") { try await core.update(id: seedId(4), title: "Back?", body: nil, notes: nil) }
        await assertThrows(.notFound, "keep offline") { try await core.setKeepOffline(favoriteId: seedId(4), keep: true) }
    }

    func testABatchWithAPurgedAndALiveFavoriteAppliesToTheLiveOne() async throws {
        // Case: 3 is purged; delete [3, 7] in one call.
        // Expected: no error; only 7 is in Recently Deleted.
        let core = seeded()
        try await core.delete(ids: [seedId(3)])
        try await core.purge(ids: [seedId(3)])
        try await core.delete(ids: [seedId(3), seedId(7)])
        let trash = try await core.trash().map(\.id)
        XCTAssertEqual(trash, [seedId(7)])
    }

    func testAPurgeThatReachedTheOtherDeviceLeavesATombstoneThere() async throws {
        // Case: the Mac deletes and purges favorite 4; once that reached the iPhone, the iPhone
        // (showing a stale Recently Deleted) purges and restores 4 itself.
        // Expected: no error on the iPhone and 4 stays gone there (notFound when opened).
        let (mac, phone) = pair()
        try await mac.delete(ids: [seedId(4)])
        try await mac.purge(ids: [seedId(4)])
        let gone = await eventually { (try? await phone.favorite(id: seedId(4))) == nil }
        XCTAssertTrue(gone)
        try await phone.purge(ids: [seedId(4)])
        try await phone.restore(ids: [seedId(4)])
        await assertThrows(.notFound) { try await phone.favorite(id: seedId(4)) }
    }

    // MARK: Deleted collections keep a tombstone (core: delete_collection)

    func testDeletingADeletedCollectionAgainChangesNothing() async throws {
        // Case: delete "School" keeping its favorites, then delete it again with its contents.
        // Expected: the second call does not throw and deletes nothing: the 4 former School
        // favorites stay live in Unsorted, Recently Deleted stays empty.
        let core = seeded()
        try await core.deleteCollection(id: SeedCollection.sales, deleteContents: false)
        try await core.deleteCollection(id: SeedCollection.sales, deleteContents: true)
        let unsorted = try await core.favorites(FavoriteQuery(unsortedOnly: true)).map(\.id)
        XCTAssertEqual(Set(unsorted), Set([1, 2, 3, 7].map(seedId)))
        let trash = try await core.trash()
        XCTAssertEqual(trash, [])
    }

    func testASubCollectionDeletedWithItsParentCanBeDeletedAgain() async throws {
        // Case: "Child" inside "Parent"; delete Parent; then delete Child on its own.
        // Expected: no error; neither is listed any more.
        let core = MockCore(deviceName: "MacBook", kind: .mac, seed: false)
        let parent = try await core.createCollection(name: "Parent", parentId: nil)
        let child = try await core.createCollection(name: "Child", parentId: parent)
        try await core.deleteCollection(id: parent, deleteContents: false)
        try await core.deleteCollection(id: child, deleteContents: true)
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, [])
    }

    func testOtherCallsOnADeletedCollectionAreNotFound() async throws {
        // Case: "Tech help" is deleted; then rename it, share it, put a new note in it, create a
        // sub-collection in it, move favorite 1 into it.
        // Expected: CoreError.notFound for each (the core's check_collection refuses deleted collections).
        let core = seeded()
        try await core.deleteCollection(id: SeedCollection.snippets, deleteContents: false)
        let id = SeedCollection.snippets
        await assertThrows(.notFound, "rename") { try await core.renameCollection(id: id, name: "Again") }
        await assertThrows(.notFound, "team") { try await core.setCollectionTeam(id: id, team: true) }
        await assertThrows(.notFound, "createText") { try await core.createText(title: nil, body: "x", kind: .text, collectionId: id) }
        await assertThrows(.notFound, "createCollection") { try await core.createCollection(name: "Sub", parentId: id) }
        await assertThrows(.notFound, "move") { try await core.move(ids: [seedId(1)], toCollection: id) }
    }

    func testCollectionCallsWithABlankIdAreNotFound() async throws {
        // Case: rename, share and delete with the id "" and "  ".
        // Expected: CoreError.notFound for each; the 4 seeded collections are unchanged.
        let core = seeded()
        let before = try await core.collections()
        for id in ["", "  "] {
            await assertThrows(.notFound, "rename \"\(id)\"") { try await core.renameCollection(id: id, name: "X") }
            await assertThrows(.notFound, "team \"\(id)\"") { try await core.setCollectionTeam(id: id, team: true) }
            await assertThrows(.notFound, "delete \"\(id)\"") { try await core.deleteCollection(id: id, deleteContents: true) }
        }
        let after = try await core.collections()
        XCTAssertEqual(after, before)
    }

    // MARK: Favorites query (core: lp-ffi opt_rid)

    func testABlankCollectionIdInAQueryMeansNoCollectionFilter() async throws {
        // Case: list with collectionId "" and "  \t", with and without unsortedOnly; one Unsorted note exists.
        // Expected: without unsortedOnly all 9 favorites; with unsortedOnly only the Unsorted note.
        let core = seeded()
        let loose = try await core.createText(title: "Loose", body: "x", kind: .text, collectionId: nil)
        for blank in ["", "  \t"] {
            let all = try await core.favorites(FavoriteQuery(collectionId: blank)).count
            XCTAssertEqual(all, 9, "\"\(blank)\"")
            let unsorted = try await core.favorites(FavoriteQuery(collectionId: blank, unsortedOnly: true)).map(\.id)
            XCTAssertEqual(unsorted, [loose], "\"\(blank)\" + unsortedOnly")
        }
    }

    // MARK: removeMember errors (core: lp-node remove_member)

    func testRemoveMemberWithoutAGroupIsNoGroup() async {
        // Case: a device that never set up sync removes some device id.
        // Expected: CoreError.noGroup.
        let core = MockCore(deviceName: "iPhone", kind: .iphone, hasGroup: false)
        await assertThrows(.noGroup) { try await core.removeMember(deviceId: "abc") }
    }

    func testARemovedDeviceCannotRemoveOthers() async throws {
        // Case: the Mac removed the iPhone; the iPhone then tries to remove the Mac.
        // Expected: CoreError.notMember; the Mac is still in its group with no nudge on the Mac side changed.
        let (mac, phone) = pair()
        try await mac.removeMember(deviceId: phone.deviceId)
        await assertThrows(.notMember) { try await phone.removeMember(deviceId: mac.deviceId) }
        let macState = try await mac.groupState()
        XCTAssertTrue(macState.hasGroup)
        XCTAssertFalse(macState.removedFromGroup)
    }

    func testRemovingTheSameDeviceTwiceIsNotFound() async throws {
        // Case: the Mac removes the iPhone, then removes it again.
        // Expected: the second call → CoreError.notFound (it is no longer a member).
        let (mac, phone) = pair()
        try await mac.removeMember(deviceId: phone.deviceId)
        await assertThrows(.notFound) { try await mac.removeMember(deviceId: phone.deviceId) }
    }

    // MARK: Discovery gate (core: recompute_gate)

    func testDiscoveryFollowsForegroundOnPhonesOnly() async {
        // Case: for a Mac, an iPhone and an iPad on an allowed network, in the foreground and in the background.
        // Expected: per row, discoveryInfo is non-nil (advertises) for the Mac in both; the iPhone and iPad only in the foreground.
        let rows: [(DeviceKind, Bool, Bool)] = [
            (.mac, true, true), (.mac, false, true),
            (.iphone, true, true), (.iphone, false, false),
            (.ipad, true, true), (.ipad, false, false),
        ]
        for (kind, foreground, advertises) in rows {
            let core = MockCore(deviceName: "Device", kind: kind)
            await core.setForeground(foreground)
            let info = await core.discoveryInfo()
            XCTAssertEqual(info != nil, advertises, "\(kind) foreground=\(foreground)")
        }
    }

    func testAPhoneAdvertisesAgainWhenItReturnsToTheForeground() async {
        // Case: an iPhone goes to the background, then back to the foreground.
        // Expected: nil in the background; the usual advertisement ("_localpocket._tcp", port 47600) again after.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        await core.setForeground(false)
        let hidden = await core.discoveryInfo()
        XCTAssertNil(hidden)
        await core.setForeground(true)
        let info = await core.discoveryInfo()
        XCTAssertEqual(info?.serviceType, "_localpocket._tcp")
        XCTAssertEqual(info?.port, 47_600)
    }

    // MARK: Remaining branches

    func testTurningTheNetworkOnKeepsSendingItemsSending() async throws {
        // Case: a note is being sent over a slow link; the network is reported allowed again.
        // Expected: its state stays "sending".
        let (mac, phone) = pair()
        defer { withExtendedLifetime(phone) {} }
        mac.syncDelay = .milliseconds(400)
        let id = try await mac.createText(title: "Slow", body: "x", kind: .text, collectionId: nil)
        await mac.setNetworkAllowed(true)
        let state = try await mac.favorite(id: id).summary.delivery
        XCTAssertEqual(state, .sending)
    }

    func testResolvingAConflictTheOtherDeviceDoesNotHaveOnlyChangesThisDevice() async throws {
        // Case: an unseeded iPhone is linked to the Mac; the Mac resolves the seeded conflict on favorite 5 (keep b).
        // Expected: on the Mac the conflict is gone and the body is version b; the iPhone still has no favorite 5.
        let mac = MockCore(deviceName: "MacBook", kind: .mac)
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        mac.syncDelay = .milliseconds(10)
        MockCore.link(mac, phone)
        try await mac.resolveConflict(favoriteId: seedId(5), choice: .b)
        let d = try await mac.favorite(id: seedId(5))
        XCTAssertNil(d.conflict)
        XCTAssertEqual(d.body, "Bake at 175 °C for 50 minutes and cover the edges with foil after half an hour.")
        // The resolution was delivered (the Mac marks it synced once the iPhone ran the change).
        let delivered = await eventually { (try? await mac.favorite(id: seedId(5)).summary.delivery) == .synced }
        XCTAssertTrue(delivered)
        await assertThrows(.notFound) { try await phone.favorite(id: seedId(5)) }
    }

    // MARK: Renaming this device (core: rename_this_device + sanitize_name)

    func testRenameThisDeviceCleansTheName() async throws {
        // Case: rename to names with surrounding spaces, control characters, CJK/emoji, and 70 characters.
        // Expected: per row, deviceName and the first listed member name equal the exact cleaned name (trimmed, control characters dropped, cut to 64).
        let rows: [(String, String, String)] = [
            ("plain", "Studio Mac", "Studio Mac"),
            ("surrounding spaces", "  Studio Mac \n", "Studio Mac"),
            ("control characters dropped", "Stu\u{0007}dio\u{0000} Mac", "Studio Mac"),
            ("CJK and emoji", "文的 iPhone 📱", "文的 iPhone 📱"),
            ("cut to 64 characters", String(repeating: "a", count: 70), String(repeating: "a", count: 64)),
        ]
        for (label, input, expected) in rows {
            let core = MockCore(deviceName: "MacBook", kind: .mac, seed: false)
            try await core.renameThisDevice(input)
            XCTAssertEqual(core.deviceName, expected, label)
            let listed = try await core.groupState().members.first?.name
            XCTAssertEqual(listed, expected, label)
        }
    }

    func testRenameThisDeviceRefusesABlankName() async {
        // Case: rename to "", "   " and a name of only control characters.
        // Expected: CoreError.invalid("Give this device a name.") and the name stays "MacBook".
        let core = MockCore(deviceName: "MacBook", kind: .mac, seed: false)
        for blank in ["", "   ", "\u{0001}\u{0002}"] {
            await assertThrows(.invalid("Give this device a name."), "\"\(blank)\"") { try await core.renameThisDevice(blank) }
        }
        XCTAssertEqual(core.deviceName, "MacBook")
    }

    func testTheOtherDeviceSeesTheNewName() async throws {
        // Case: a linked pair; the iPhone renames itself to "Wen's iPhone".
        // Expected: the Mac's member list shows "Wen's iPhone" for it.
        let (mac, phone) = pair()
        try await phone.renameThisDevice("Wen's iPhone")
        let names = try await mac.groupState().members.map(\.name)
        XCTAssertEqual(names, ["MacBook", "Wen's iPhone"])
    }
}
