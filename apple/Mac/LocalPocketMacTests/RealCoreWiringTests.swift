import XCTest
import AppKit
import LocalPocketKit
import LocalPocketRustCore
@testable import LocalPocketMac

/// The app's models on the real core (RustCore in a temporary folder, in-memory secrets), plus the
/// contract-v1.2 adoptions that don't need a core.
@MainActor
final class RealCoreWiringTests: XCTestCase {
    private var dir: URL!
    private var core: RustCore!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-mac-tests-\(UUID().uuidString)", isDirectory: true)
        core = try RustCore.make(dataDirectory: dir, deviceName: "Test Mac", kind: .mac, profile: .desktop,
                                 secrets: InMemorySecretStore(), options: .init(networkAllowed: false, thumbnails: false, testMode: true))
    }

    override func tearDown() async throws {
        await core?.shutdown()
        core = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func library() -> LibraryModel {
        let toasts = ToastCenter()
        return LibraryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core))
    }

    func testFreshLibraryHasNoGroup() async throws {
        // Case: a new real-core library.
        // Expected: no group, only this device; Devices offers to create one.
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertEqual(g.members.map(\.isThisDevice), [true])
        let dev = DevicesModel(core: core, toasts: ToastCenter())
        await dev.refresh()
        XCTAssertFalse(dev.group.hasGroup, "Devices offers Create your sync group")
    }

    func testCountsAndUnsortedComeFromTheCore() async throws {
        // Case: one loose note and one in a collection on the real core.
        // Expected: all 2, unsorted 1, the collection 1; Unsorted lists the loose note and asks the core with unsortedOnly.
        let lib = library()
        let a = await lib.createText(title: "Loose", body: "Not in a collection", collectionId: nil)
        let cid = try await core.createCollection(name: "Kit", parentId: nil)
        let b = await lib.createText(title: "Filed", body: "In the kit", collectionId: cid)
        XCTAssertNotNil(a); XCTAssertNotNil(b)
        await lib.refreshCounts()
        XCTAssertEqual(lib.allCount, 2)
        XCTAssertEqual(lib.unsortedCount, 1)
        XCTAssertEqual(lib.collectionCounts[cid], 1)
        lib.sidebar = .unsorted
        await lib.reload()
        XCTAssertEqual(lib.items.map(\.id), [a!])
        XCTAssertTrue(lib.query(offset: 0, limit: 10).unsortedOnly)
    }

    func testSearchChineseTwoCharacters() async throws {
        // Case: search "会议" on the real core.
        // Expected: only the Chinese meeting note.
        let lib = library()
        let id = await lib.createText(title: "会议纪要", body: "周三下午两点开会", collectionId: nil)
        _ = await lib.createText(title: "Groceries", body: "Milk, eggs", collectionId: nil)
        lib.search = "会议"
        await lib.reload()
        XCTAssertEqual(lib.items.map(\.id), [id!])
    }

    func testHistoryCopyAgainUsesClipContent() async throws {
        // Case: a Finder file clip on the real core; its file deleted; Copy.
        // Expected: subtitle "Just now · Finder · Reference only · 0 bytes copied"; clipContent is the file; after deleting it Copy warns.
        let toasts = ToastCenter()
        let h = HistoryModel(core: core, toasts: toasts, status: SyncStatusModel(core: core))
        let file = dir.appendingPathComponent("Report.txt")
        try "report".write(to: file, atomically: true, encoding: .utf8)
        try await core.recordClip(NewClip(content: .file(url: file, bookmark: Bookmarks.make(for: file), nameOnly: false), sourceApp: "Finder"))
        await h.refresh()
        let clip = try XCTUnwrap(h.clips.first { $0.kind == .file })
        XCTAssertEqual(HistoryModel.subtitle(clip), "Just now · Finder · Reference only · 0 bytes copied")
        let content = try await core.clipContent(id: clip.id)
        guard case .file(let u) = content else { return XCTFail("\(content)") }
        XCTAssertEqual(u.resolvingSymlinksInPath().path, file.resolvingSymlinksInPath().path)
        try FileManager.default.removeItem(at: file)
        await h.copy(clip)
        XCTAssertEqual(toasts.current?.style, .warning, "a missing original can't be copied again")
    }

    func testTransferPausedClearsProgress() {
        // Case: progress 5/10, paused (disconnected), progress again.
        // Expected: 0.5, then no progress and paused, then not paused.
        let lib = library()
        lib.transferProgress(favoriteId: "f1", done: 5, total: 10)
        XCTAssertEqual(lib.transfers["f1"], 0.5)
        lib.transferPaused(favoriteId: "f1", reason: .disconnected)
        XCTAssertNil(lib.transfers["f1"])
        XCTAssertEqual(lib.pausedTransfers["f1"], .disconnected)
        lib.transferProgress(favoriteId: "f1", done: 6, total: 10)
        XCTAssertNil(lib.pausedTransfers["f1"])
    }
}

final class WiringUtilityTests: XCTestCase {
    func testParseAddress() {
        // Case: typed addresses with and without port, IPv6 with and without brackets, empty.
        // Expected: host/port for valid ones, nil for the rest.
        XCTAssertEqual(LocalAddress.parse("192.168.1.20:52011")?.host, "192.168.1.20")
        XCTAssertEqual(LocalAddress.parse(" Studio-Mac.local:4000 ")?.port, 4000)
        XCTAssertEqual(LocalAddress.parse("[fe80::1]:8080")?.host, "fe80::1")
        XCTAssertEqual(LocalAddress.parse("10.0.0.2 7000")?.port, 7000)
        XCTAssertNil(LocalAddress.parse("192.168.1.20"))
        XCTAssertNil(LocalAddress.parse("host:0"))
        XCTAssertNil(LocalAddress.parse("fe80::1:80"))
        XCTAssertNil(LocalAddress.parse(""))
    }

    func testDeliveryLinesUseCodes() {
        // Case: delivery codes upToDate, waitingForWiFi, downloading 42%, paused, other.
        // Expected: the localized lines; other uses the core text.
        func line(_ code: DeliveryCode, _ status: String = "x") -> String {
            Fmt.deliveryLine(DeviceDelivery(deviceId: "d", deviceName: "iPhone", deviceKind: .iphone, isThisDevice: false, status: status, ok: true, code: code))
        }
        XCTAssertEqual(line(.upToDate), "Up to date")
        XCTAssertEqual(line(.waitingForWiFi), "Waiting for Wi-Fi")
        XCTAssertEqual(line(.downloading, "Downloading… 42%"), "Downloading… 42%")
        XCTAssertEqual(line(.paused), "Sync paused")
        XCTAssertEqual(line(.other, "Something new"), "Something new")
    }

    @MainActor
    func testNameOnlyClipNeedsAFilePick() {   // TC44
        // Case: a name-only image clip in the Direct build.
        // Expected: needs a file pick; subtitle ends with the name-only text.
        let core = MockCore(deviceName: "Mac", kind: .mac)
        let h = HistoryModel(core: core, toasts: ToastCenter(), status: SyncStatusModel(core: core))
        let clip = HistoryClip(id: "c", kind: .image, text: "a.png", sourceApp: "Finder", copiedAt: Date(), byteSize: nil,
                               storedAs: "File name only · drag it in to save", pinned: false, sourceMissing: false, favorited: false, nameOnly: true)
        h.fullFileAccess = true
        XCTAssertTrue(h.needsFilePick(clip))
        XCTAssertTrue(HistoryModel.subtitle(clip).hasSuffix("File name only · drag it in to save"))
    }

    func testFileSecretStoreRoundTrip() throws {
        // Case: set, get and delete a secret in the file store.
        // Expected: nil before, the bytes after (file mode 0600), nil after delete.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-secrets-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let s = FileSecretStore(directory: dir)
        XCTAssertNil(try s.get(key: "lp.identity.sign"))
        try s.set(key: "lp.identity.sign", value: Data([1, 2, 3]))
        XCTAssertEqual(try s.get(key: "lp.identity.sign"), Data([1, 2, 3]))
        let attrs = try FileManager.default.attributesOfItem(atPath: dir.appendingPathComponent("lp.identity.sign").path)
        XCTAssertEqual((attrs[.posixPermissions] as? NSNumber)?.intValue, 0o600)
        try s.delete(key: "lp.identity.sign")
        XCTAssertNil(try s.get(key: "lp.identity.sign"))
    }
}
