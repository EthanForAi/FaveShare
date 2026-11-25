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

    func testWriterRejectsEmptyText() {
        XCTAssertThrowsError(try InboxWriter(group: group).writeText("  \n", collectionId: nil))
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    func testWriterMissingSourceLeavesNothingBehind() {
        let missing = root.appendingPathComponent("nope.mov")
        XCTAssertThrowsError(try InboxWriter(group: group).writeFile(copying: missing, type: .movie, collectionId: nil))
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    func testFilenameSanitizing() {
        XCTAssertEqual(InboxWriter.sanitizedFilename("../../etc/passwd"), "-..-etc-passwd")
        XCTAssertEqual(InboxWriter.sanitizedFilename(".hidden"), "hidden")
        XCTAssertEqual(InboxWriter.sanitizedFilename("manifest.json"), "shared-manifest.json")
        XCTAssertEqual(InboxWriter.sanitizedFilename("   "), "Shared file")
        let long = InboxWriter.sanitizedFilename(String(repeating: "a", count: 400) + ".mp4")
        XCTAssertLessThanOrEqual(long.count, 200)
        XCTAssertTrue(long.hasSuffix(".mp4"))
    }

    func testManifestToleratesUnknownFields() throws {
        let json = #"{"version":2,"type":"link","url":"https://example.com","createdAt":"2026-11-25T10:00:00Z","future":{"x":1}}"#
        let m = try InboxManifest.decode(Data(json.utf8))
        XCTAssertEqual(m.type, .link)
        XCTAssertEqual(m.url, "https://example.com")
    }

    func testCollectionsSnapshotRoundTrip() throws {
        let s = CollectionsSnapshot(collections: [.init(id: "c1", name: "Sales kit", colorIndex: 0)])
        try s.save(to: group)
        XCTAssertEqual(CollectionsSnapshot.load(from: group), s)
        XCTAssertEqual(CollectionsSnapshot.load(from: AppGroup(root: root.appendingPathComponent("none"))).collections, [])
    }

    // MARK: Ingestor (main app side)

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

    func testPermanentFailureDropsFolder() async throws {
        let dir = try InboxWriter(group: group).writeFile(copying: try makeSource("gone.pdf"), type: .file, collectionId: nil)
        try FileManager.default.removeItem(at: dir.appendingPathComponent("gone.pdf"))
        let report = await InboxIngestor(group: group, importer: SpyImporter()).ingest()
        XCTAssertEqual(report.failures.count, 1)
        XCTAssertFalse(report.failures[0].kept)
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    func testCorruptManifestIsDropped() async throws {
        let dir = group.inboxURL.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data("{not json".utf8).write(to: dir.appendingPathComponent("manifest.json"))
        let report = await InboxIngestor(group: group, importer: SpyImporter()).ingest()
        XCTAssertEqual(report.failures.count, 1)
        XCTAssertTrue(inboxFolders().isEmpty)
    }

    func testDeletedCollectionFallsBackToUnsorted() async throws {
        try InboxWriter(group: group).writeText("hello", collectionId: "deleted-collection")
        let spy = SpyImporter()
        spy.rejectCollection = "deleted-collection"
        let report = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertEqual(report.imported.count, 1)
        XCTAssertEqual(spy.lastCollection, .some(nil))
    }

    func testImportedMarkerPreventsDoubleImport() async throws {
        let dir = try InboxWriter(group: group).writeText("already done", collectionId: nil)
        try Data("fav".utf8).write(to: dir.appendingPathComponent(".imported"))
        let spy = SpyImporter()
        let report = await InboxIngestor(group: group, importer: spy).ingest()
        XCTAssertTrue(report.isEmpty)
        XCTAssertEqual(spy.calls, 0)
        XCTAssertTrue(inboxFolders().isEmpty)
    }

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
