import XCTest
@testable import LocalPocketKit

// "Send to …" (docs/protocol-send.md §8): the shared words and rules, and MockCore's simulation.

final class SendTextTests: XCTestCase {
    private func clip(_ id: String, _ kind: FavoriteKind, _ text: String) -> HistoryClip {
        HistoryClip(id: id, kind: kind, text: text, sourceApp: nil, copiedAt: Date(), byteSize: 1, storedAs: "",
                    pinned: false, sourceMissing: false, favorited: false, fromDevice: "iPhone", sent: true)
    }

    func testTargetsOrderComputersFirstKeepingCoreOrder() {
        // Case: a phone, a Mac, an Android phone and a Windows PC in the core's order.
        let t = [SendTarget(id: "1", name: "Pixel", kind: .android, online: false),
                 SendTarget(id: "2", name: "Studio Mac", kind: .mac, online: false),
                 SendTarget(id: "3", name: "iPhone", kind: .iphone, online: false),
                 SendTarget(id: "4", name: "Desk PC", kind: .windows, online: false)]
        // Expected: computers first (Mac, PC as given), then phones as given.
        XCTAssertEqual(SendText.ordered(t).map(\.id), ["2", "4", "1", "3"])
        // Case: no targets. Expected: none (the section is hidden).
        XCTAssertEqual(SendText.ordered([]), [])
    }

    func testMarkNearbyFromBonjourInstances() {
        // Case: two kit targets, one whose instance the browse found, one never seen (no instance).
        let t = [SendTarget(id: "a", name: "Mac", kind: .mac, online: false, instance: "lp-aaaa"),
                 SendTarget(id: "b", name: "PC", kind: .windows, online: false, instance: "lp-bbbb"),
                 SendTarget(id: "c", name: "Old", kind: .mac, online: false, instance: nil)]
        let marked = SendText.markNearby(t, seenInstances: ["lp-aaaa", "lp-zzzz"])
        // Expected: only "a" is Nearby.
        XCTAssertEqual(marked.map(\.online), [true, false, false])
        // Case: empty browse. Expected: nobody Nearby.
        XCTAssertEqual(SendText.markNearby(t, seenInstances: []).map(\.online), [false, false, false])
    }

    func testOutcomeMessagesUseTheExactWords() {
        // Case: every outcome sent to "Studio Mac".
        let n = "Studio Mac"
        // Expected: all arrived → no message.
        XCTAssertNil(SendText.message(for: .sent(stored: 3, failed: 0), itemCount: 3, target: n))
        // Expected: the §8 table, word for word.
        XCTAssertEqual(SendText.message(for: .sent(stored: 2, failed: 1), itemCount: 3, target: n),
                       "Sent 2 of 3 to Studio Mac. Send the others again.")
        XCTAssertEqual(SendText.message(for: .refused(.historyOff, neededBytes: 0), itemCount: 1, target: n),
                       "Turn on History on Studio Mac to send things there.")
        XCTAssertEqual(SendText.message(for: .refused(.noSpace, neededBytes: 5_000_000), itemCount: 1, target: n),
                       "Studio Mac needs \(ByteCountFormatter.string(fromByteCount: 5_000_000, countStyle: .file)) more free space.")
        XCTAssertEqual(SendText.message(for: .refused(.notYourDevice, neededBytes: 0), itemCount: 1, target: n),
                       "Studio Mac isn't one of your devices any more.")
        XCTAssertEqual(SendText.message(for: .refused(.busy, neededBytes: 0), itemCount: 1, target: n),
                       "Studio Mac is busy. Try again in a moment.")
        XCTAssertEqual(SendText.message(for: .refused(.needsUpdate, neededBytes: 0), itemCount: 1, target: n),
                       "Update FaveShare on Studio Mac to send things there.")
    }

    func testErrorMessages() {
        // Case: the file is gone. Expected: "Couldn't read one of the items…".
        XCTAssertEqual(SendText.message(for: CoreError.sourceMissing, target: "Mac"),
                       "Couldn't read one of the items. Try sharing it again.")
        // Case: timed out, closed, anything else (also a non-core error). Expected: "Couldn't reach".
        let reach = "Couldn't reach Mac. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi."
        XCTAssertEqual(SendText.message(for: CoreError.other("timed out"), target: "Mac"), reach)
        XCTAssertEqual(SendText.message(for: CoreError.notMember, target: "Mac"), reach)
        XCTAssertEqual(SendText.message(for: CocoaError(.fileReadUnknown), target: "Mac"), reach)
    }

    func testFixedWords() {
        // Expected: the §8 wording.
        XCTAssertEqual(SendText.sending(to: "Mac"), "Sending to Mac…")
        XCTAssertEqual(SendText.sent(to: "Mac"), "Sent to Mac")
        XCTAssertEqual(SendText.footnote, "Sends straight to that device. It lands in History there.")
        XCTAssertEqual(SendText.needsSubscription, "Sending needs a FaveShare subscription. Open FaveShare to start your free month.")
        XCTAssertEqual(SendText.nearby, "Nearby")
    }

    func testArrivalToasts() {
        // Case: one item of each kind, copied. Expected: the kind word.
        XCTAssertEqual(SendText.arrivalToast(kinds: [.image], from: "iPhone", copied: true), "Photo from iPhone · copied, ready to paste")
        XCTAssertEqual(SendText.arrivalToast(kinds: [.video], from: "iPhone", copied: true), "Video from iPhone · copied, ready to paste")
        XCTAssertEqual(SendText.arrivalToast(kinds: [.file], from: "iPhone", copied: true), "File from iPhone · copied, ready to paste")
        XCTAssertEqual(SendText.arrivalToast(kinds: [.text], from: "iPhone", copied: true), "Text from iPhone · copied, ready to paste")
        XCTAssertEqual(SendText.arrivalToast(kinds: [.code], from: "iPhone", copied: true), "Text from iPhone · copied, ready to paste")
        XCTAssertEqual(SendText.arrivalToast(kinds: [.link], from: "iPhone", copied: true), "Link from iPhone · copied, ready to paste")
        // Case: several, copied / setting off.
        XCTAssertEqual(SendText.arrivalToast(kinds: [.image, .text, .file], from: "iPhone", copied: true), "3 items from iPhone · copied, ready to paste")
        XCTAssertEqual(SendText.arrivalToast(kinds: [.link], from: "iPhone", copied: false), "Link from iPhone is in History")
        XCTAssertEqual(SendText.arrivalToast(kinds: [.image, .image], from: "iPhone", copied: false), "2 items from iPhone are in History")
    }

    func testClipboardRule() {
        // Case: one link. Expected: the link stays a link.
        XCTAssertEqual(SentClipboardPlan.make([clip("1", .link, "https://a.example")]), .text("https://a.example", link: true))
        // Case: text + link + code. Expected: joined with a newline, not a link.
        XCTAssertEqual(SentClipboardPlan.make([clip("1", .text, "a"), clip("2", .link, "https://b"), clip("3", .code, "c")]),
                       .text("a\nhttps://b\nc", link: false))
        // Case: two links. Expected: plain text joined (only a single link stays a link).
        XCTAssertEqual(SentClipboardPlan.make([clip("1", .link, "https://a"), clip("2", .link, "https://b")]), .text("https://a\nhttps://b", link: false))
        // Case: exactly one picture. Expected: the picture.
        XCTAssertEqual(SentClipboardPlan.make([clip("p", .image, "a.jpg")]), .picture(clipId: "p"))
        // Case: one picture and a text. Expected: files only (the picture's file; the text is left out).
        XCTAssertEqual(SentClipboardPlan.make([clip("p", .image, "a.jpg"), clip("t", .text, "hi")]), .files(clipIds: ["p"]))
        // Case: two pictures and a video. Expected: all three files in order.
        XCTAssertEqual(SentClipboardPlan.make([clip("p1", .image, "a"), clip("p2", .image, "b"), clip("v", .video, "c")]),
                       .files(clipIds: ["p1", "p2", "v"]))
        // Case: one video / one file. Expected: files.
        XCTAssertEqual(SentClipboardPlan.make([clip("v", .video, "a.mov")]), .files(clipIds: ["v"]))
        XCTAssertEqual(SentClipboardPlan.make([clip("f", .file, "a.pdf")]), .files(clipIds: ["f"]))
        // Case: nothing (all removed before the event was handled). Expected: nothing.
        XCTAssertEqual(SentClipboardPlan.make([]), .nothing)
    }

    func testClipsInEventOrder() {
        // Case: History lists newest first; the event lists oldest first and one id is gone.
        let h = [clip("3", .text, "c"), clip("2", .text, "b"), clip("1", .text, "a")]
        // Expected: the event's order, missing ids skipped.
        XCTAssertEqual(SentClipboardPlan.clips(["1", "x", "3"], in: h).map(\.id), ["1", "3"])
    }
}

final class MockCoreSendTests: XCTestCase {
    private func pair() -> (MockCore, MockCore) {
        let phone = MockCore(deviceName: "iPhone 17", kind: .iphone, seed: false)
        let mac = MockCore(deviceName: "Studio Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        return (phone, mac)
    }

    private func tempFile(_ name: String, _ bytes: Data) -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let u = dir.appendingPathComponent(name)
        try? bytes.write(to: u)
        return u
    }

    func testTargetsAreTheLinkedDeviceOnly() async throws {
        // Case: linked phone + Mac, demo teammates on. Expected: only the Mac, online; teammates never.
        let (phone, mac) = pair()
        phone.demoTeammates = true
        let t = try await phone.sendTargets()
        XCTAssertEqual(t.map(\.id), [mac.deviceId])
        XCTAssertEqual(t.first?.name, "Studio Mac")
        XCTAssertEqual(t.first?.kind, .mac)
        XCTAssertEqual(t.first?.online, true)
        // Case: no group. Expected: no targets, no kit.
        let alone = MockCore(deviceName: "x", kind: .iphone, seed: false, hasGroup: false)
        let none = try await alone.sendTargets()
        XCTAssertEqual(none, [])
        let kit = try await alone.sendKit()
        XCTAssertNil(kit)
        // Expected: a kit while in a group.
        let k = try await phone.sendKit()
        XCTAssertNotNil(k)
    }

    func testRemovedDeviceIsNoLongerATarget() async throws {
        // Case: the Mac removes the phone. Expected: the phone has no targets; a send says not yours.
        let (phone, mac) = pair()
        try await mac.removeMember(deviceId: phone.deviceId)
        let t = try await phone.sendTargets()
        XCTAssertEqual(t, [])
        let out = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "hi")], progress: nil)
        XCTAssertEqual(out, .refused(.notYourDevice, neededBytes: 0))
        // Case: leaving the group. Expected: no kit.
        try await phone.leaveGroup()
        let kit = try await phone.sendKit()
        XCTAssertNil(kit)
    }

    func testSendArrivesAsSentHistoryWithEventAndProgress() async throws {
        // Case: a text, a link and a 2 KB picture sent from the phone to the Mac.
        let (phone, mac) = pair()
        let log = EventLog(mac)
        let pic = tempFile("Beach.jpg", Data(repeating: 7, count: 2048))
        let progress = ProgressRecorder()
        let out = try await phone.sendItems(to: mac.deviceId, items: [
            SendItem(kind: .text, text: "Shopping list"),
            SendItem(kind: .link, text: "https://example.com"),
            SendItem(kind: .image, name: "Beach.jpg", mime: "image/jpeg", fileURL: pic),
        ], progress: { d, t in progress.add(d, t) })
        // Expected: all 3 stored; progress 0/2048 then 2048/2048.
        XCTAssertEqual(out, .sent(stored: 3, failed: 0))
        XCTAssertEqual(progress.calls.map { [$0.0, $0.1] }, [[0, 2048], [2048, 2048]])
        let events = await log.settled(atLeast: 2)
        guard case .sentItemsArrived(let from, let name, let ids)? = events.last else { return XCTFail("\(events)") }
        // Expected: from the phone, three clip ids oldest first.
        XCTAssertEqual(from, phone.deviceId)
        XCTAssertEqual(name, "iPhone 17")
        XCTAssertEqual(ids.count, 3)
        let h = try await mac.history(search: "")
        let clips = SentClipboardPlan.clips(ids, in: h)
        XCTAssertEqual(clips.map(\.kind), [.text, .link, .image])
        XCTAssertEqual(clips.map(\.sent), [true, true, true])
        XCTAssertEqual(clips.map(\.fromDevice), ["iPhone 17", "iPhone 17", "iPhone 17"])
        // Expected: the picture is downloaded, keeps its name, has no expiry, and is a file to copy.
        XCTAssertEqual(clips[2].receivedFile?.downloaded, true)
        XCTAssertEqual(clips[2].text, "Beach.jpg")
        guard case .file(let url) = try await mac.clipContent(id: ids[2]) else { return XCTFail() }
        XCTAssertEqual(url.lastPathComponent, "Beach.jpg")
        XCTAssertEqual(try Data(contentsOf: url).count, 2048)
        // Case: the clipboard file cleanup runs far in the future. Expected: sent items stay.
        mac.simulateClipFilesExpired(now: Date().addingTimeInterval(86_400 * 7))
        let after = try await mac.history(search: "")
        XCTAssertEqual(after.filter(\.sent).count, 3)
        // Expected: the sender's own History is unchanged (nothing is recorded on the phone).
        let mine = try await phone.history(search: "")
        XCTAssertEqual(mine.count, 0)
        // Expected: the send is logged for tests.
        XCTAssertEqual(phone.sentLog.count, 1)
    }

    func testSaveToFavoritesFromASentItem() async throws {
        // Case: a sent file is saved as a favorite on the Mac. Expected: a favorite; the clip is marked favorited.
        let (phone, mac) = pair()
        let f = tempFile("Report.pdf", Data("pdf".utf8))
        _ = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .file, name: "Report.pdf", fileURL: f)], progress: nil)
        let id = try await mac.history(search: "").first!.id
        let r = try await mac.favoriteFromHistory(clipId: id)
        XCTAssertFalse(r.favoriteId.isEmpty)
        let c = try await mac.history(search: "").first!
        XCTAssertTrue(c.favorited)
        // Case: remove the sent item. Expected: gone from History.
        try await mac.removeClips(ids: [id])
        let h = try await mac.history(search: "")
        XCTAssertEqual(h.count, 0)
    }

    func testHistoryOffRefusesAndStoresNothing() async throws {
        // Case: History is off on the Mac. Expected: refused historyOff; nothing in the Mac's History; no event.
        let (phone, mac) = pair()
        var s = await mac.settings(); s.historyEnabled = false
        try await mac.updateSettings(s)
        let out = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "x")], progress: nil)
        XCTAssertEqual(out, .refused(.historyOff, neededBytes: 0))
        let h = try await mac.history(search: "")
        XCTAssertEqual(h.count, 0)
    }

    func testErrors() async throws {
        let (phone, mac) = pair()
        // Case: a file that is gone. Expected: throws sourceMissing.
        await assertThrows(.sourceMissing) {
            try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .file, name: "x", fileURL: URL(fileURLWithPath: "/nonexistent/x"))], progress: nil)
        }
        // Case: the Mac is off the network. Expected: a thrown error (not reachable).
        await mac.setNetworkAllowed(false)
        do {
            _ = try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "x")], progress: nil)
            XCTFail("expected a throw")
        } catch {}
        await mac.setNetworkAllowed(true)
        // Case: an unknown target. Expected: not your device.
        let out = try await phone.sendItems(to: "someone-else", items: [SendItem(kind: .text, text: "x")], progress: nil)
        XCTAssertEqual(out, .refused(.notYourDevice, neededBytes: 0))
        // Case: an injected error. Expected: that error.
        phone.sendError = .other("boom")
        await assertThrows(.other("boom")) { try await phone.sendItems(to: mac.deviceId, items: [SendItem(kind: .text, text: "x")], progress: nil) }
    }

    func testSettingDefaultsOnAndRoundTrips() async throws {
        // Case: a new core. Expected: sentToClipboard on by default; turning it off is kept.
        let core = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        let s0 = await core.settings()
        XCTAssertTrue(s0.sentToClipboard)
        var s = s0; s.sentToClipboard = false
        try await core.updateSettings(s)
        let s1 = await core.settings()
        XCTAssertFalse(s1.sentToClipboard)
        XCTAssertTrue(Settings().sentToClipboard)
    }

    func testDefaultProtocolImplementation() async throws {
        // Case: a core that does not implement sending. Expected: no targets, no kit, not-yours.
        final class Bare: LocalPocketCore, @unchecked Sendable {
            let inner = MockCore(deviceName: "x", kind: .mac, seed: false)
            var deviceId: String { inner.deviceId }
            var deviceName: String { inner.deviceName }
            func events() -> AsyncStream<CoreEvent> { inner.events() }
            func favorites(_ query: FavoriteQuery) async throws -> [FavoriteSummary] { [] }
            func favorite(id: String) async throws -> FavoriteDetail { throw CoreError.notFound }
            func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String { "" }
            func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult { throw CoreError.notFound }
            func update(id: String, title: String?, body: String?, notes: String?) async throws {}
            func saveEdit(from start: FavoriteDetail, title: String?, body: String?, notes: String?) async throws {}
            func setTags(id: String, tags: [String]) async throws {}
            func move(ids: [String], toCollection collectionId: String?) async throws {}
            func setPinned(id: String, pinned: Bool) async throws {}
            func delete(ids: [String]) async throws {}
            func restore(ids: [String]) async throws {}
            func purge(ids: [String]) async throws {}
            func trash() async throws -> [TrashItem] { [] }
            func resolveConflict(favoriteId: String, choice: ConflictChoice) async throws {}
            func duplicateSuggestions() async throws -> [DuplicateGroup] { [] }
            func collections() async throws -> [CollectionInfo] { [] }
            func createCollection(name: String, parentId: String?) async throws -> String { "" }
            func renameCollection(id: String, name: String) async throws {}
            func setCollectionTeam(id: String, team: Bool) async throws {}
            func deleteCollection(id: String, deleteContents: Bool) async throws {}
            func ensureLocal(favoriteId: String) async throws -> AssetLocalState { .none }
            func setKeepOffline(favoriteId: String, keep: Bool) async throws {}
            func fileURL(favoriteId: String) async throws -> URL? { nil }
            func history(search: String) async throws -> [HistoryClip] { [] }
            func recordClip(_ clip: NewClip) async throws -> String? { nil }
            func favoriteFromHistory(clipId: String) async throws -> SaveResult { throw CoreError.notFound }
            func setClipPinned(id: String, pinned: Bool) async throws {}
            func removeClips(ids: [String]) async throws {}
            func clearHistory() async throws {}
            func groupState() async throws -> GroupState { try await inner.groupState() }
            func createGroup(password: String, personName: String?) async throws {}
            func join(endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async throws {}
            func newDeviceCode() async throws -> String { "" }
            func setPersonName(_ name: String) async throws {}
            func leaveGroup() async throws {}
            func removePerson(personId: String) async throws {}
            func newInvite(myDevice: Bool) async throws -> Invite { try await inner.newInvite(myDevice: myDevice) }
            func joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) async throws {}
            func downloadClip(id: String) async throws {}
            func setClipThumbnail(id: String, jpeg: Data) async throws {}
            func clipThumbnail(id: String) async -> Data? { nil }
            func removeMember(deviceId: String) async throws {}
            func changePassword(_ newPassword: String) async throws {}
            func revealPassword() async throws -> String? { nil }
            func renameThisDevice(_ name: String) async throws {}
            func syncStatus() async -> SyncStatus { await inner.syncStatus() }
            func syncNow() async {}
            func setNetworkAllowed(_ allowed: Bool) async {}
            func discoveryInfo() async -> DiscoveryInfo? { nil }
            func peersChanged(_ endpoints: [PeerEndpoint]) async {}
            func setForeground(_ foreground: Bool) async {}
            func settings() async -> Settings { Settings() }
            func updateSettings(_ s: Settings) async throws {}
            func storageReport() async throws -> StorageReport { try await inner.storageReport() }
            func runMaintenance() async throws {}
        }
        let b: any LocalPocketCore = Bare()
        let t = try await b.sendTargets()
        XCTAssertEqual(t, [])
        let k = try await b.sendKit()
        XCTAssertNil(k)
        let o = try await b.sendItems(to: "x", items: [SendItem(kind: .text, text: "x")], progress: nil)
        XCTAssertEqual(o, .refused(.notYourDevice, neededBytes: 0))
    }
}

final class ProgressRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var _calls: [(Int64, Int64)] = []
    func add(_ d: Int64, _ t: Int64) { lock.withLock { _calls.append((d, t)) } }
    var calls: [(Int64, Int64)] { lock.withLock { _calls } }
}

final class SendKitRefresherTests: XCTestCase {
    func testWritesThrottlesAndDeletes() async throws {
        // Case: a phone in a group refreshes the kit, again 1 s later, then forced, then 20 s later.
        let phone = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let mac = MockCore(deviceName: "Mac", kind: .mac, seed: false)
        MockCore.link(phone, mac)
        let store = MemorySendKitStore()
        let r = SendKitRefresher(core: phone, store: store, minInterval: 15)
        let t0 = Date()
        // Expected: the first run writes the kit once.
        let ran0 = await r.refresh(now: t0)
        XCTAssertTrue(ran0)
        let kit = try await phone.sendKit()
        XCTAssertEqual(store.read(), kit)
        XCTAssertEqual(store.writes, 1)
        // Expected: 1 s later it is throttled (no core call, no write).
        let ran1 = await r.refresh(now: t0.addingTimeInterval(1))
        XCTAssertFalse(ran1)
        // Expected: forced or after the interval it runs, but the same kit is not written again.
        let ran2 = await r.refresh(force: true, now: t0.addingTimeInterval(2))
        XCTAssertTrue(ran2)
        let ran3 = await r.refresh(now: t0.addingTimeInterval(20))
        XCTAssertTrue(ran3)
        XCTAssertEqual(store.writes, 1)
        // Case: the phone leaves the group. Expected: the next refresh deletes the kit.
        try await phone.leaveGroup()
        await r.refresh(force: true)
        XCTAssertNil(store.read())
        XCTAssertEqual(store.writes, 2)
        // Expected: with nothing stored and no kit, nothing is written.
        await r.refresh(force: true)
        XCTAssertEqual(store.writes, 2)
    }

    func testAKitThatFailsToBuildKeepsTheLastOne() async {
        // Case: the core throws while making the kit. Expected: the stored kit stays.
        let store = MemorySendKitStore(Data([1, 2]))
        let core = ThrowingKitCore()
        let r = SendKitRefresher(core: core, store: store)
        await r.refresh(force: true)
        XCTAssertEqual(store.read(), Data([1, 2]))
        XCTAssertEqual(store.writes, 0)
    }
}

/// A core whose `sendKit` throws (everything else from MockCore's protocol defaults).
final class ThrowingKitCore: LocalPocketCore, @unchecked Sendable {
    let inner = MockCore(deviceName: "x", kind: .iphone, seed: false)
    var deviceId: String { inner.deviceId }
    var deviceName: String { inner.deviceName }
    func sendKit() async throws -> Data? { throw CoreError.other("db busy") }
    func events() -> AsyncStream<CoreEvent> { inner.events() }
    func favorites(_ query: FavoriteQuery) async throws -> [FavoriteSummary] { [] }
    func favorite(id: String) async throws -> FavoriteDetail { throw CoreError.notFound }
    func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String { "" }
    func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult { throw CoreError.notFound }
    func update(id: String, title: String?, body: String?, notes: String?) async throws {}
    func saveEdit(from start: FavoriteDetail, title: String?, body: String?, notes: String?) async throws {}
    func setTags(id: String, tags: [String]) async throws {}
    func move(ids: [String], toCollection collectionId: String?) async throws {}
    func setPinned(id: String, pinned: Bool) async throws {}
    func delete(ids: [String]) async throws {}
    func restore(ids: [String]) async throws {}
    func purge(ids: [String]) async throws {}
    func trash() async throws -> [TrashItem] { [] }
    func resolveConflict(favoriteId: String, choice: ConflictChoice) async throws {}
    func duplicateSuggestions() async throws -> [DuplicateGroup] { [] }
    func collections() async throws -> [CollectionInfo] { [] }
    func createCollection(name: String, parentId: String?) async throws -> String { "" }
    func renameCollection(id: String, name: String) async throws {}
    func setCollectionTeam(id: String, team: Bool) async throws {}
    func deleteCollection(id: String, deleteContents: Bool) async throws {}
    func ensureLocal(favoriteId: String) async throws -> AssetLocalState { .none }
    func setKeepOffline(favoriteId: String, keep: Bool) async throws {}
    func fileURL(favoriteId: String) async throws -> URL? { nil }
    func history(search: String) async throws -> [HistoryClip] { [] }
    func recordClip(_ clip: NewClip) async throws -> String? { nil }
    func favoriteFromHistory(clipId: String) async throws -> SaveResult { throw CoreError.notFound }
    func setClipPinned(id: String, pinned: Bool) async throws {}
    func removeClips(ids: [String]) async throws {}
    func clearHistory() async throws {}
    func groupState() async throws -> GroupState { try await inner.groupState() }
    func createGroup(password: String, personName: String?) async throws {}
    func join(endpoint: PeerEndpoint, password: String, as joinAs: JoinAs) async throws {}
    func newDeviceCode() async throws -> String { "" }
    func setPersonName(_ name: String) async throws {}
    func leaveGroup() async throws {}
    func removePerson(personId: String) async throws {}
    func newInvite(myDevice: Bool) async throws -> Invite { try await inner.newInvite(myDevice: myDevice) }
    func joinWithInvite(endpoint: PeerEndpoint, code: String, name: String?) async throws {}
    func downloadClip(id: String) async throws {}
    func setClipThumbnail(id: String, jpeg: Data) async throws {}
    func clipThumbnail(id: String) async -> Data? { nil }
    func removeMember(deviceId: String) async throws {}
    func changePassword(_ newPassword: String) async throws {}
    func revealPassword() async throws -> String? { nil }
    func renameThisDevice(_ name: String) async throws {}
    func syncStatus() async -> SyncStatus { await inner.syncStatus() }
    func syncNow() async {}
    func setNetworkAllowed(_ allowed: Bool) async {}
    func discoveryInfo() async -> DiscoveryInfo? { nil }
    func peersChanged(_ endpoints: [PeerEndpoint]) async {}
    func setForeground(_ foreground: Bool) async {}
    func settings() async -> Settings { Settings() }
    func updateSettings(_ s: Settings) async throws {}
    func storageReport() async throws -> StorageReport { try await inner.storageReport() }
    func runMaintenance() async throws {}
}
