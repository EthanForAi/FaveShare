import XCTest
import LocalPocketKit
import LocalPocketInbox
@testable import LocalPocketPlatform

final class InboxTests: XCTestCase {
    var root: URL!
    var group: AppGroup!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-inbox-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        group = AppGroup(root: root)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func inboxFolders() -> [URL] {
        (try? FileManager.default.contentsOfDirectory(at: group.inboxURL, includingPropertiesForKeys: nil)) ?? []
    }

    private func makeSource(_ name: String, bytes: Int = 1024) throws -> URL {
        let src = root.appendingPathComponent("src-\(UUID().uuidString)").appendingPathComponent(name)
        try FileManager.default.createDirectory(at: src.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 7, count: bytes).write(to: src)
        return src
    }

    // MARK: Writer (Share Extension side)

    // Case: the Share Extension writer copies a 4,096-byte "Quote 2026.pdf" as a file into collection c1.
    // Expected: manifest.json has type .file, payloadFile and originalFilename "Quote 2026.pdf", collectionId "c1";
    // the payload copy is 4,096 bytes and the source file still exists (copied, not moved).
    func testWriterWritesPayloadThenManifest() throws {
        let src = try makeSource("Quote 2026.pdf", bytes: 4096)
        let dir = try InboxWriter(group: group).writeFile(copying: src, type: .file, collectionId: "c1", sourceApp: "com.apple.DocumentsApp")
        let manifest = try InboxManifest.decode(Data(contentsOf: dir.appendingPathComponent("manifest.json")))
        XCTAssertEqual(manifest.type, .file)
        XCTAssertEqual(manifest.payloadFile, "Quote 2026.pdf")
        XCTAssertEqual(manifest.originalFilename, "Quote 2026.pdf")
        XCTAssertEqual(manifest.collectionId, "c1")
        XCTAssertEqual(try Data(contentsOf: dir.appendingPathComponent("Quote 2026.pdf")).count, 4096)
        XCTAssertTrue(FileManager.default.fileExists(atPath: src.path), "the source is copied, not moved")
    }

    // Case: writeText is called with whitespace-only text ("  \n").
    // Expected: it throws, and the inbox has no folders.
    func testWriterRejectsEmptyText() {
        XCTAssertThrowsError(try InboxWriter(group: group).writeText("  \n", collectionId: nil))
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    // Case: writeFile is asked to copy a movie file that does not exist.
    // Expected: it throws, and the inbox has no folders (no half-written folder left).
    func testWriterMissingSourceLeavesNothingBehind() {
        let missing = root.appendingPathComponent("nope.mov")
        XCTAssertThrowsError(try InboxWriter(group: group).writeFile(copying: missing, type: .movie, collectionId: nil))
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    // Case: sanitizedFilename on a path-traversal name, a dot-file, "manifest.json", blanks, and a 400-char name ending .mp4.
    // Expected: "-..-etc-passwd", "hidden", "shared-manifest.json", "Shared file"; the long name is at most 200 chars and keeps ".mp4".
    func testFilenameSanitizing() {
        XCTAssertEqual(InboxWriter.sanitizedFilename("../../etc/passwd"), "-..-etc-passwd")
        XCTAssertEqual(InboxWriter.sanitizedFilename(".hidden"), "hidden")
        XCTAssertEqual(InboxWriter.sanitizedFilename("manifest.json"), "shared-manifest.json")
        XCTAssertEqual(InboxWriter.sanitizedFilename("   "), "Shared file")
        let long = InboxWriter.sanitizedFilename(String(repeating: "a", count: 400) + ".mp4")
        XCTAssertLessThanOrEqual(long.count, 200)
        XCTAssertTrue(long.hasSuffix(".mp4"))
    }

    // Case: a version-2 link manifest JSON with an extra unknown "future" object is decoded.
    // Expected: decoding succeeds with type .link and url "https://example.com".
    func testManifestToleratesUnknownFields() throws {
        let json = #"{"version":2,"type":"link","url":"https://example.com","createdAt":"2026-11-25T10:00:00Z","future":{"x":1}}"#
        let m = try InboxManifest.decode(Data(json.utf8))
        XCTAssertEqual(m.type, .link)
        XCTAssertEqual(m.url, "https://example.com")
    }

    // Case: a snapshot with one collection (c1 "Sales kit", color 0) is saved to the app group, then loaded; also load from an empty group.
    // Expected: the loaded snapshot equals the saved one; loading from a group with no snapshot gives an empty collection list.
    func testCollectionsSnapshotRoundTrip() throws {
        let s = CollectionsSnapshot(collections: [.init(id: "c1", name: "Sales kit", colorIndex: 0)])
        try s.save(to: group)
        XCTAssertEqual(CollectionsSnapshot.load(from: group), s)
        XCTAssertEqual(CollectionsSnapshot.load(from: AppGroup(root: root.appendingPathComponent("none"))).collections, [])
    }

    // MARK: Ingestor (main app side)

    // Case: the inbox holds a text, a link titled "Pricing" and a 2,048-byte image IMG_2041.HEIC; the ingestor imports into a MockCore.
    // Expected: report has 3 imported and no failures; inbox folders are removed; favorites have kinds {text, link, image},
    // a link titled "Pricing" and an item titled "IMG_2041.HEIC" of 2,048 bytes.
    func testIngestTextLinkAndFileIntoMockCore() async throws {
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let writer = InboxWriter(group: group)
        try writer.writeText("Thanks, see you Monday", collectionId: nil)
        try writer.writeLink(URL(string: "https://northwind.example/pricing")!, title: "Pricing", collectionId: nil)
        let src = try makeSource("IMG_2041.HEIC", bytes: 2048)
        try writer.writeFile(copying: src, type: .image, collectionId: nil)

        let report = await InboxIngestor(group: group, importer: CoreAdapter(core)).ingest()
        XCTAssertEqual(report.imported.count, 3)
        XCTAssertTrue(report.failures.isEmpty)
        XCTAssertTrue(inboxFolders().isEmpty, "folders are removed after success")

        let favs = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(Set(favs.map(\.kind)), [.text, .link, .image])
        XCTAssertTrue(favs.contains { $0.title == "Pricing" && $0.kind == .link })
        XCTAssertTrue(favs.contains { $0.title == "IMG_2041.HEIC" && $0.byteSize == 2048 })
    }

    // Case: one text is written to the inbox and ingest() runs twice.
    // Expected: the second report is empty and the core holds exactly 1 favorite.
    func testIngestIsIdempotent() async throws {
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        try InboxWriter(group: group).writeText("once", collectionId: nil)
        let ingestor = InboxIngestor(group: group, importer: CoreAdapter(core))
        _ = await ingestor.ingest()
        let second = await ingestor.ingest()
        XCTAssertTrue(second.isEmpty)
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 1)
    }

    // Case: an inbox folder has a payload but no manifest; ingest now, then again with the clock 1 hour later (staleAfter 60 s).
    // Expected: first run reports 1 pending and keeps the folder; the stale run reports 0 pending and removes it;
    // the importer is never called.
    func testIncompleteFolderIsLeftAloneThenCleanedWhenStale() async throws {
        let dir = group.inboxURL.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data(repeating: 1, count: 10).write(to: dir.appendingPathComponent("half.mov"))
        let spy = SpyImporter()

        let fresh = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertEqual(fresh.pending, 1)
        XCTAssertEqual(inboxFolders().count, 1)

        let later = InboxIngestor(group: group, importer: spy, staleAfter: 60, now: { Date().addingTimeInterval(3600) })
        let stale = await later.ingest()
        XCTAssertEqual(stale.pending, 0)
        XCTAssertTrue(inboxFolders().isEmpty)
        XCTAssertEqual(spy.calls, 0)
    }

    // Case: importing a movie fails with CoreError.noSpace; then the error is cleared and ingest runs again.
    // Expected: first run has 1 failure marked kept and the folder stays; the retry imports 1 item and the inbox is empty.
    func testTransientFailureKeepsFolderForRetry() async throws {
        try InboxWriter(group: group).writeFile(copying: try makeSource("big.mov"), type: .movie, collectionId: nil)
        let spy = SpyImporter()
        spy.fileError = CoreError.noSpace(neededBytes: 1_000)
        let report = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertEqual(report.failures.count, 1)
        XCTAssertTrue(report.failures[0].kept)
        XCTAssertEqual(inboxFolders().count, 1)

        spy.fileError = nil
        let retry = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertEqual(retry.imported.count, 1)
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    // Case: a file manifest is written but its payload file is deleted before ingest.
    // Expected: 1 failure with kept == false, and the folder is removed.
    func testPermanentFailureDropsFolder() async throws {
        let dir = try InboxWriter(group: group).writeFile(copying: try makeSource("gone.pdf"), type: .file, collectionId: nil)
        try FileManager.default.removeItem(at: dir.appendingPathComponent("gone.pdf"))
        let report = await InboxIngestor(group: group, importer: SpyImporter()).ingest()
        XCTAssertEqual(report.failures.count, 1)
        XCTAssertFalse(report.failures[0].kept)
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    // Case: an inbox folder holds a manifest.json that is not valid JSON.
    // Expected: 1 failure is reported and the folder is removed.
    func testCorruptManifestIsDropped() async throws {
        let dir = group.inboxURL.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data("{not json".utf8).write(to: dir.appendingPathComponent("manifest.json"))
        let report = await InboxIngestor(group: group, importer: SpyImporter()).ingest()
        XCTAssertEqual(report.failures.count, 1)
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    // Case: a text targets collection "deleted-collection", which the importer rejects.
    // Expected: the item is still imported (1 imported) and the last import used collection nil (Unsorted).
    func testDeletedCollectionFallsBackToUnsorted() async throws {
        try InboxWriter(group: group).writeText("hello", collectionId: "deleted-collection")
        let spy = SpyImporter()
        spy.rejectCollection = "deleted-collection"
        let report = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertEqual(report.imported.count, 1)
        XCTAssertEqual(spy.lastCollection, .some(nil))
    }

    // Case: an inbox folder already carries an ".imported" marker file.
    // Expected: the report is empty, the importer is called 0 times, and the folder is removed.
    func testImportedMarkerPreventsDoubleImport() async throws {
        let dir = try InboxWriter(group: group).writeText("already done", collectionId: nil)
        try Data("fav".utf8).write(to: dir.appendingPathComponent(".imported"))
        let spy = SpyImporter()
        let report = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertTrue(report.isEmpty)
        XCTAssertEqual(spy.calls, 0)
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    // Case: five texts are in the inbox and three ingest() calls run concurrently against a slow (20 ms) importer.
    // Expected: the three reports import 5 items in total and the importer is called exactly 5 times.
    func testConcurrentCallsImportOnce() async throws {
        for i in 0..<5 { try InboxWriter(group: group).writeText("note \(i)", collectionId: nil) }
        let spy = SpyImporter()
        spy.delay = .milliseconds(20)
        let ingestor = InboxIngestor(group: group, importer: spy)
        async let a = ingestor.ingest()
        async let b = ingestor.ingest()
        async let c = ingestor.ingest()
        let total = await [a, b, c].map(\.imported.count).reduce(0, +)
        XCTAssertEqual(total, 5)
        XCTAssertEqual(spy.calls, 5)
    }

    // Case: "first" is written, then (1.1 s later) "second"; then ingest runs.
    // Expected: the importer receives bodies in order ["first", "second"].
    func testItemsImportInShareOrder() async throws {
        let w = InboxWriter(group: group)
        try w.writeText("first", collectionId: nil)
        try await Task.sleep(for: .milliseconds(1100)) // manifest dates have second precision
        try w.writeText("second", collectionId: nil)
        let spy = SpyImporter()
        _ = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertEqual(spy.bodies, ["first", "second"])
    }
}

/// Records calls; can fail on demand.
final class SpyImporter: InboxImporting, @unchecked Sendable {
    private let lock = NSLock()
    var calls = 0
    var bodies: [String] = []
    var lastCollection: String??
    var fileError: Error?
    var rejectCollection: String?
    var delay: Duration?

    func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String {
        if let delay { try? await Task.sleep(for: delay) }
        if let r = rejectCollection, collectionId == r { throw CoreError.notFound }
        lock.withLock { calls += 1; bodies.append(body); lastCollection = .some(collectionId) }
        return UUID().uuidString
    }

    func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult {
        if let fileError { throw fileError }
        lock.withLock { calls += 1; lastCollection = .some(collectionId) }
        return SaveResult(favoriteId: UUID().uuidString, alreadyIn: nil)
    }
}
