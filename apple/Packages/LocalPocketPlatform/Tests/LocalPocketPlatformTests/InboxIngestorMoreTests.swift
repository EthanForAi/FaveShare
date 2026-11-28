import XCTest
import LocalPocketKit
import LocalPocketInbox
@testable import LocalPocketPlatform

/// The main-app side of the hand-over: `InboxIngestor` moving shared items into the library.
/// Complements `InboxTests.swift` (happy path, idempotency, stale folders, marker, concurrency).
final class InboxIngestorMoreTests: XCTestCase {
    private var root: URL!
    private var group: AppGroup!
    private var writer: InboxWriter!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-inbox-i-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        group = AppGroup(root: root)
        writer = InboxWriter(group: group)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: group.inboxURL.path)
        try? FileManager.default.removeItem(at: root)
    }

    private func inboxFolders() -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: group.inboxURL.path)) ?? []).sorted()
    }

    private func makeSource(_ name: String, bytes: Int = 64) throws -> URL {
        let dir = root.appendingPathComponent("src-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(name)
        try Data(repeating: 7, count: bytes).write(to: url)
        return url
    }

    /// Writes an item folder by hand: any manifest (or raw bytes), optional payload files.
    @discardableResult
    private func makeItem(_ name: String = UUID().uuidString, manifest: InboxManifest? = nil, rawManifest: Data? = nil,
                          payloads: [String: Int] = [:]) throws -> URL {
        let dir = group.inboxURL.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        for (file, bytes) in payloads { try Data(repeating: 3, count: bytes).write(to: dir.appendingPathComponent(file)) }
        if let manifest { try manifest.encoded().write(to: dir.appendingPathComponent("manifest.json")) }
        if let rawManifest { try rawManifest.write(to: dir.appendingPathComponent("manifest.json")) }
        return dir
    }

    private func date(_ offset: TimeInterval) -> Date { Date(timeIntervalSince1970: 1_795_600_800 + offset) }

    // MARK: Nothing to do

    func testNoInboxFolderIsAnEmptyReport() async {
        // Case: the App Group has no inbox folder yet (nothing was ever shared).
        // Expected: an empty report (nothing imported, no failures, nothing pending) and no importer calls.
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertTrue(report.isEmpty)
        XCTAssertEqual(report.imported, [])
        XCTAssertEqual(report.failures.count, 0)
        XCTAssertEqual(report.pending, 0)
        XCTAssertEqual(importer.calls, [])
    }

    func testStrayFilesAndHiddenFoldersAreLeftAlone() async throws {
        // Case: the inbox holds a plain file, a ".DS_Store" and a hidden folder with a valid manifest.
        // Expected: none of them is imported, counted or deleted.
        try FileManager.default.createDirectory(at: group.inboxURL, withIntermediateDirectories: true)
        try Data("x".utf8).write(to: group.inboxURL.appendingPathComponent("notes.txt"))
        try Data("x".utf8).write(to: group.inboxURL.appendingPathComponent(".DS_Store"))
        try makeItem(".hidden-item", manifest: InboxManifest(type: .text, text: "hidden", createdAt: date(0)))
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertTrue(report.isEmpty)
        XCTAssertEqual(report.pending, 0)
        XCTAssertEqual(importer.calls, [])
        XCTAssertEqual(inboxFolders(), [".DS_Store", ".hidden-item", "notes.txt"])
    }

    // MARK: What reaches the core

    func testEachItemTypeCallsTheCoreWithItsFields() async throws {
        // Case: one item of each type (text, link, image, movie, file), each with a title and a collection.
        // Expected: text → createText(kind text, the text); link → createText(kind link, the URL);
        // image / movie / file → importFile(the payload inside the item folder, with its bytes);
        // title and collection are passed on; the report lists the five items in creation order with
        // the ids the core returned; the inbox is empty afterwards.
        try makeItem("1", manifest: InboxManifest(type: .text, title: "Note", text: "Hello there", collectionId: "c1", createdAt: date(1)))
        try makeItem("2", manifest: InboxManifest(type: .link, title: "Site", url: "https://example.com/a", collectionId: "c2", createdAt: date(2)))
        try makeItem("3", manifest: InboxManifest(type: .image, payloadFile: "p.heic", title: "Photo", collectionId: "c3", createdAt: date(3)), payloads: ["p.heic": 30])
        try makeItem("4", manifest: InboxManifest(type: .movie, payloadFile: "m.mov", title: nil, collectionId: nil, createdAt: date(4)), payloads: ["m.mov": 40])
        try makeItem("5", manifest: InboxManifest(type: .file, payloadFile: "d.pdf", title: "Doc", collectionId: "c5", createdAt: date(5)), payloads: ["d.pdf": 50])
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(importer.calls, [
            .text(kind: .text, title: "Note", body: "Hello there", collection: "c1"),
            .text(kind: .link, title: "Site", body: "https://example.com/a", collection: "c2"),
            .file(folder: "3", name: "p.heic", bytes: 30, title: "Photo", collection: "c3"),
            .file(folder: "4", name: "m.mov", bytes: 40, title: nil, collection: nil),
            .file(folder: "5", name: "d.pdf", bytes: 50, title: "Doc", collection: "c5"),
        ])
        XCTAssertEqual(report.imported, [
            .init(favoriteId: "fav-1", type: .text, alreadyIn: nil), .init(favoriteId: "fav-2", type: .link, alreadyIn: nil),
            .init(favoriteId: "fav-3", type: .image, alreadyIn: nil), .init(favoriteId: "fav-4", type: .movie, alreadyIn: nil),
            .init(favoriteId: "fav-5", type: .file, alreadyIn: nil),
        ])
        XCTAssertEqual(report.failures.count, 0)
        XCTAssertEqual(inboxFolders(), [])
    }

    func testLinkFallsBackToTextAndEmptyContentIsPassedAsEmpty() async throws {
        // Case: a link manifest with no `url` but a `text`; a link with neither; a text manifest without `text`.
        // Expected: the importer gets the text as the link body, then "" and "" (the core decides
        // what to do with an empty body).
        try makeItem("1", manifest: InboxManifest(type: .link, text: "https://fallback.example", createdAt: date(1)))
        try makeItem("2", manifest: InboxManifest(type: .link, createdAt: date(2)))
        try makeItem("3", manifest: InboxManifest(type: .text, createdAt: date(3)))
        let importer = RecordingImporter()
        _ = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(importer.calls, [
            .text(kind: .link, title: nil, body: "https://fallback.example", collection: nil),
            .text(kind: .link, title: nil, body: "", collection: nil),
            .text(kind: .text, title: nil, body: "", collection: nil),
        ])
    }

    func testEmptyContentIsRefusedByTheCoreAndDropped() async throws {
        // Case: with a real (mock) core: a text manifest without text and a link manifest without URL.
        // Expected: both fail with the core's wording ("Write something first." / "Add a link first."),
        // are not kept for a retry, the folders are removed and no favorite is created.
        try makeItem("1", manifest: InboxManifest(type: .text, createdAt: date(1)))
        try makeItem("2", manifest: InboxManifest(type: .link, createdAt: date(2)))
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let report = await InboxIngestor(group: group, importer: CoreAdapter(core)).ingest()
        XCTAssertEqual(report.imported, [])
        XCTAssertEqual(report.failures.map(\.folder), ["1", "2"])
        XCTAssertEqual(report.failures.map { $0.error as? CoreError }, [.invalid("Write something first."), .invalid("Add a link first.")])
        XCTAssertEqual(report.failures.map(\.kept), [false, false])
        XCTAssertEqual(inboxFolders(), [])
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 0)
    }

    func testAlreadySavedHintIsPassedThrough() async throws {
        // Case: the core answers a file import with "already in Sales kit".
        // Expected: the report carries the hint with the new favorite's id.
        try writer.writeFile(copying: try makeSource("Brochure.pdf"), type: .file, collectionId: nil)
        let importer = RecordingImporter()
        importer.alreadyIn = "Sales kit"
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(report.imported, [.init(favoriteId: "fav-1", type: .file, alreadyIn: "Sales kit")])
    }

    // MARK: Payload problems

    func testFileItemWithoutAUsablePayloadIsDropped() async throws {
        // Case: file-type manifests whose payload is not named, is named but missing, or points outside
        // the item folder ("../outside.txt", with such a file really present next to the inbox).
        // Expected: each fails with sourceMissing, is not kept, its folder is removed; the importer
        // is never called and the outside file is untouched.
        try Data("secret".utf8).write(to: root.appendingPathComponent("outside.txt"))
        try FileManager.default.createDirectory(at: group.inboxURL, withIntermediateDirectories: true)
        try Data("secret".utf8).write(to: group.inboxURL.appendingPathComponent("outside.txt"))
        try makeItem("1", manifest: InboxManifest(type: .image, payloadFile: nil, createdAt: date(1)), payloads: ["unnamed.png": 5])
        try makeItem("2", manifest: InboxManifest(type: .movie, payloadFile: "gone.mov", createdAt: date(2)))
        try makeItem("3", manifest: InboxManifest(type: .file, payloadFile: "../outside.txt", createdAt: date(3)))
        try makeItem("4", manifest: InboxManifest(type: .file, payloadFile: "../../outside.txt", createdAt: date(4)))
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(report.failures.map(\.folder), ["1", "2", "3", "4"])
        XCTAssertEqual(report.failures.map { $0.error as? CoreError }, [.sourceMissing, .sourceMissing, .sourceMissing, .sourceMissing])
        XCTAssertEqual(report.failures.map(\.kept), [false, false, false, false])
        XCTAssertEqual(importer.calls, [])
        XCTAssertEqual(inboxFolders(), ["outside.txt"])
        XCTAssertEqual(try String(contentsOf: root.appendingPathComponent("outside.txt"), encoding: .utf8), "secret")
    }

    func testUnreadableManifestsAreDroppedAndReported() async throws {
        // Case: manifest.json is empty, cut off, valid JSON of another shape, or has an unknown type.
        // Expected: each folder is removed and reported as a failure with invalid("Unreadable shared item."),
        // not kept; the importer is never called. A good item in the same inbox is still imported.
        try makeItem("1", rawManifest: Data())
        try makeItem("2", rawManifest: Data(#"{"version":1,"type":"text","text":"cut"#.utf8))
        try makeItem("3", rawManifest: Data("[1,2,3]".utf8))
        try makeItem("4", rawManifest: Data(#"{"version":1,"type":"audio","createdAt":"2026-11-25T10:00:00Z"}"#.utf8), payloads: ["a.m4a": 9])
        try makeItem("5", manifest: InboxManifest(type: .text, text: "good", createdAt: date(5)))
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(Set(report.failures.map(\.folder)), ["1", "2", "3", "4"])
        XCTAssertEqual(report.failures.count, 4)
        for failure in report.failures {
            XCTAssertEqual(failure.error as? CoreError, .invalid("Unreadable shared item."), failure.folder)
            XCTAssertFalse(failure.kept, failure.folder)
        }
        XCTAssertEqual(importer.calls, [.text(kind: .text, title: nil, body: "good", collection: nil)])
        XCTAssertEqual(report.imported.count, 1)
        XCTAssertEqual(inboxFolders(), [])
    }

    func testManifestFromANewerWriterIsStillImported() async throws {
        // Case: a version-2 manifest with fields this version does not know.
        // Expected: it is imported like a version-1 item (the manifest is tolerant by design).
        let json = #"{"version":2,"type":"link","url":"https://example.com/v2","title":"Newer","createdAt":"2026-11-25T10:00:00Z","reader":{"mode":"dark"}}"#
        try makeItem("1", rawManifest: Data(json.utf8))
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(importer.calls, [.text(kind: .link, title: "Newer", body: "https://example.com/v2", collection: nil)])
        XCTAssertEqual(report.imported.count, 1)
        XCTAssertEqual(inboxFolders(), [])
    }

    // MARK: Errors from the core

    func testPermanentAndTransientErrorClassification() {
        // Case: every CoreError variant and a non-core error.
        // Expected: sourceMissing, invalid, corrupt and notFound are permanent (retrying cannot
        // help); everything else, including unknown errors, is transient.
        let table: [(Error, Bool)] = [
            (CoreError.sourceMissing, true), (CoreError.invalid("x"), true), (CoreError.corrupt, true), (CoreError.notFound, true),
            (CoreError.noSpace(neededBytes: 1), false), (CoreError.wrongPassword(attemptsLeft: 1), false), (CoreError.wrongDeviceCode, false),
            (CoreError.tooManyAttempts(retryAfterSeconds: 1), false), (CoreError.versionMismatch, false), (CoreError.notMember, false),
            (CoreError.noGroup, false), (CoreError.networkNotAllowed, false), (CoreError.other("db busy"), false),
            (CocoaError(.fileWriteOutOfSpace), false), (URLError(.timedOut), false),
        ]
        for (error, permanent) in table { XCTAssertEqual(InboxIngestor.isPermanent(error), permanent, "\(error)") }
    }

    func testTransientErrorsKeepTheItemUntilItSucceeds() async throws {
        // Case: the core fails a text import with "no space", then "db busy", then a system error;
        // the fourth run works.
        // Expected: the first three runs report one kept failure each (with that error), leave the folder
        // with its manifest in place and import nothing; the fourth imports it once and removes the folder.
        try makeItem("only", manifest: InboxManifest(type: .text, text: "keep trying", createdAt: date(0)))
        let importer = RecordingImporter()
        let ingestor = InboxIngestor(group: group, importer: importer)
        let errors: [Error] = [CoreError.noSpace(neededBytes: 10), CoreError.other("db busy"), CocoaError(.fileWriteUnknown)]
        for (i, error) in errors.enumerated() {
            importer.failNext = [error]
            let report = await ingestor.ingest()
            XCTAssertEqual(report.imported, [], "run \(i)")
            XCTAssertEqual(report.failures.map(\.folder), ["only"], "run \(i)")
            XCTAssertEqual(report.failures.map(\.kept), [true], "run \(i)")
            XCTAssertEqual(report.failures.first.map { "\($0.error)" }, "\(error)", "run \(i)")
            XCTAssertTrue(FileManager.default.fileExists(atPath: group.inboxURL.appendingPathComponent("only/manifest.json").path), "run \(i)")
        }
        let report = await ingestor.ingest()
        XCTAssertEqual(report.imported, [.init(favoriteId: "fav-1", type: .text, alreadyIn: nil)])
        XCTAssertEqual(report.failures.count, 0)
        XCTAssertEqual(inboxFolders(), [])
        XCTAssertEqual(importer.calls, [.text(kind: .text, title: nil, body: "keep trying", collection: nil)])
    }

    func testOneFailingItemDoesNotBlockTheOthers() async throws {
        // Case: three items; the core refuses the second for now (transient) and accepts the others.
        // Expected: the first and third are imported and removed; the second is reported as kept and stays.
        try makeItem("1", manifest: InboxManifest(type: .text, text: "one", createdAt: date(1)))
        try makeItem("2", manifest: InboxManifest(type: .text, text: "two", createdAt: date(2)))
        try makeItem("3", manifest: InboxManifest(type: .text, text: "three", createdAt: date(3)))
        let importer = RecordingImporter()
        importer.failBodies = ["two": CoreError.networkNotAllowed]
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(report.imported.map(\.favoriteId), ["fav-1", "fav-2"])
        XCTAssertEqual(report.failures.map(\.folder), ["2"])
        XCTAssertEqual(report.failures.map(\.kept), [true])
        XCTAssertEqual(report.failures.first?.error as? CoreError, .networkNotAllowed)
        XCTAssertEqual(inboxFolders(), ["2"])
    }

    func testDeletedCollectionFallbackForFilesAndItsLimits() async throws {
        // Case: (a) a file shared into a collection the core no longer has; (b) a text without a
        // collection that the core answers with notFound; (c) a text whose retry in Unsorted is also notFound.
        // Expected: (a) importFile is called with the collection, then again without, and succeeds;
        // (b) one call, a permanent failure, folder dropped; (c) two calls, a permanent failure, folder dropped.
        try makeItem("a", manifest: InboxManifest(type: .file, payloadFile: "f.pdf", collectionId: "gone", createdAt: date(1)), payloads: ["f.pdf": 8])
        try makeItem("b", manifest: InboxManifest(type: .text, text: "no collection", createdAt: date(2)))
        try makeItem("c", manifest: InboxManifest(type: .text, text: "always missing", collectionId: "gone", createdAt: date(3)))
        let importer = RecordingImporter()
        importer.missingCollections = ["gone"]
        importer.failBodies = ["no collection": CoreError.notFound, "always missing": CoreError.notFound]
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(importer.attempts, [
            "file f.pdf in gone", "file f.pdf in Unsorted",
            "text no collection in Unsorted",
            "text always missing in gone", "text always missing in Unsorted",
        ])
        XCTAssertEqual(report.imported, [.init(favoriteId: "fav-1", type: .file, alreadyIn: nil)])
        XCTAssertEqual(report.failures.map(\.folder), ["b", "c"])
        XCTAssertEqual(report.failures.map { $0.error as? CoreError }, [.notFound, .notFound])
        XCTAssertEqual(report.failures.map(\.kept), [false, false])
        XCTAssertEqual(inboxFolders(), [])
    }

    func testSharingIntoACollectionWithTheMockCore() async throws {
        // Case: with a real (mock) core: one note shared into "Recipes" (sample collection 2), one into a collection
        // that was deleted after the share sheet's snapshot was taken.
        // Expected: the first lands in Recipes; the second is saved to Unsorted instead of
        // being lost or filed under a collection that does not exist.
        let core = MockCore(deviceName: "iPhone", kind: .iphone)
        try makeItem("1", manifest: InboxManifest(type: .text, title: "Filed", text: "into replies", collectionId: "c0000000000000000000000000000002", createdAt: date(1)))
        try makeItem("2", manifest: InboxManifest(type: .text, title: "Orphan", text: "collection is gone", collectionId: "c-deleted", createdAt: date(2)))
        let report = await InboxIngestor(group: group, importer: CoreAdapter(core)).ingest()
        XCTAssertEqual(report.imported.count, 2)
        XCTAssertEqual(report.failures.count, 0)
        let filed = try await core.favorite(id: report.imported[0].favoriteId).summary
        XCTAssertEqual(filed.title, "Filed")
        XCTAssertEqual(filed.collectionId, "c0000000000000000000000000000002")
        let orphan = try await core.favorite(id: report.imported[1].favoriteId).summary
        XCTAssertEqual(orphan.title, "Orphan")
        XCTAssertNil(orphan.collectionId)
    }

    // MARK: Order

    func testItemsAreImportedOldestFirstWhateverTheFolderNames() async throws {
        // Case: four items whose folder names sort z, m, a, k but were created in the order a, k, m, z
        // reversed (z first … a last), plus one much older item named "zz".
        // Expected: import order follows the manifests' creation times, oldest first.
        try makeItem("z", manifest: InboxManifest(type: .text, text: "first", createdAt: date(10)))
        try makeItem("m", manifest: InboxManifest(type: .text, text: "second", createdAt: date(20)))
        try makeItem("a", manifest: InboxManifest(type: .text, text: "fourth", createdAt: date(40)))
        try makeItem("k", manifest: InboxManifest(type: .text, text: "third", createdAt: date(30)))
        try makeItem("zz", manifest: InboxManifest(type: .text, text: "zeroth", createdAt: date(-86_400)))
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer).ingest()
        XCTAssertEqual(importer.bodies, ["zeroth", "first", "second", "third", "fourth"])
        XCTAssertEqual(report.imported.map(\.favoriteId), ["fav-1", "fav-2", "fav-3", "fav-4", "fav-5"])
    }

    // MARK: Incomplete and stale folders

    func testIncompleteFoldersArePendingUntilStale() async throws {
        // Case: three folders without a manifest (the extension is still copying), last modified 10 s,
        // exactly 60 s and 61 s before "now"; the stale limit is 60 s.
        // Expected: the first two are counted as pending and kept (the limit is "older than");
        // the 61-second one is removed. Nothing is imported and a pending-only report counts as empty.
        let now = Date(timeIntervalSince1970: Date().timeIntervalSince1970.rounded(.down))   // whole seconds survive the file system exactly
        for (name, age) in [("fresh", 10.0), ("edge", 60.0), ("stale", 61.0)] {
            let dir = try makeItem(name, payloads: ["half.mov": 5])
            try FileManager.default.setAttributes([.modificationDate: now.addingTimeInterval(-age)], ofItemAtPath: dir.path)
        }
        let importer = RecordingImporter()
        let report = await InboxIngestor(group: group, importer: importer, staleAfter: 60, now: { now }).ingest()
        XCTAssertEqual(report.pending, 2)
        XCTAssertTrue(report.isEmpty, "pending items are neither imports nor failures")
        XCTAssertEqual(inboxFolders(), ["edge", "fresh"])
        XCTAssertEqual(importer.calls, [])
    }

    func testAFolderBecomesAnItemOnceItsManifestArrives() async throws {
        // Case: a folder with only its payload (pending); then the manifest is written, as the extension does last.
        // Expected: first run: pending 1, nothing imported; second run: imported, folder gone.
        let dir = try makeItem("late", payloads: ["clip.mov": 12])
        let importer = RecordingImporter()
        let ingestor = InboxIngestor(group: group, importer: importer)
        let first = await ingestor.ingest()
        XCTAssertEqual(first.pending, 1)
        XCTAssertEqual(importer.calls, [])
        try InboxManifest(type: .movie, payloadFile: "clip.mov", createdAt: date(0)).encoded().write(to: dir.appendingPathComponent("manifest.json"))
        let second = await ingestor.ingest()
        XCTAssertEqual(second.pending, 0)
        XCTAssertEqual(importer.calls, [.file(folder: "late", name: "clip.mov", bytes: 12, title: nil, collection: nil)])
        XCTAssertEqual(inboxFolders(), [])
    }

    // MARK: Idempotency

    func testRunningAgainNeverImportsTwice() async throws {
        // Case: three items; ingest is run three times in a row with the mock core.
        // Expected: the first run imports 3; the second and third import nothing; the library has 3 favorites.
        try writer.writeText("one", collectionId: nil)
        try writer.writeLink(try XCTUnwrap(URL(string: "https://example.com")), collectionId: nil)
        try writer.writeFile(copying: try makeSource("a.png"), type: .image, collectionId: nil)
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let ingestor = InboxIngestor(group: group, importer: CoreAdapter(core))
        let first = await ingestor.ingest()
        let second = await ingestor.ingest()
        let third = await InboxIngestor(group: group, importer: CoreAdapter(core)).ingest()
        XCTAssertEqual([first.imported.count, second.imported.count, third.imported.count], [3, 0, 0])
        XCTAssertTrue(second.isEmpty && third.isEmpty)
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 3)
    }

    func testAFolderThatCannotBeDeletedIsNotImportedAgain() async throws {
        // Case: the item is imported but its folder cannot be removed (the inbox is read-only at that
        // moment); ingest runs again while it is still read-only and once more after it is writable.
        // Expected: exactly one import in total; later runs import nothing.
        try makeItem("stuck", manifest: InboxManifest(type: .text, text: "import me once", createdAt: date(0)))
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: group.inboxURL.path)
        try XCTSkipIf(FileManager.default.isWritableFile(atPath: group.inboxURL.path), "running as a user that ignores directory permissions")
        let importer = RecordingImporter()
        let ingestor = InboxIngestor(group: group, importer: importer)
        let first = await ingestor.ingest()
        XCTAssertEqual(first.imported.count, 1)
        XCTAssertEqual(inboxFolders(), ["stuck"], "the folder itself could not be removed")
        let second = await ingestor.ingest()
        XCTAssertEqual(second.imported.count, 0)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: group.inboxURL.path)
        let third = await ingestor.ingest()
        XCTAssertEqual(third.imported.count, 0)
        XCTAssertEqual(importer.calls, [.text(kind: .text, title: nil, body: "import me once", collection: nil)])
    }

    func testAnItemSharedDuringARunIsPickedUpByTheSameRun() async throws {
        // Case: a run is in the middle of importing when the extension writes a second item and the
        // app asks for another ingest (the Darwin signal).
        // Expected: the second call returns at once with an empty report; the first call makes one
        // more pass and reports both imports; each item reaches the core once.
        try makeItem("1", manifest: InboxManifest(type: .text, text: "first", createdAt: date(1)))
        let importer = RecordingImporter()
        importer.holdBodies = ["first"]
        let ingestor = InboxIngestor(group: group, importer: importer)
        let running = Task { await ingestor.ingest() }
        let started = await importer.waitUntilHeld()
        XCTAssertTrue(started)
        try makeItem("2", manifest: InboxManifest(type: .text, text: "second", createdAt: date(2)))
        let overlapping = await ingestor.ingest()
        XCTAssertTrue(overlapping.isEmpty)
        XCTAssertEqual(overlapping.pending, 0)
        importer.release()
        let report = await running.value
        XCTAssertEqual(report.imported.map(\.favoriteId), ["fav-1", "fav-2"])
        XCTAssertEqual(importer.bodies, ["first", "second"])
        XCTAssertEqual(inboxFolders(), [])
    }

    // MARK: End to end with the writer and the mock core

    func testAFullShareOfFiftyAttachmentsIsImported() async throws {
        // Case: 20 photos, 10 videos and 20 documents (the extension's limits) written by InboxWriter, then ingested.
        // Expected: 50 imports, no failures, an empty inbox; the library has 20 images, 10 videos and 20 files.
        for i in 0..<20 { try writer.writeFile(copying: try makeSource("IMG_\(i).jpg", bytes: 10 + i), type: .image, collectionId: nil) }
        for i in 0..<10 { try writer.writeFile(copying: try makeSource("MOV_\(i).mov", bytes: 100 + i), type: .movie, collectionId: nil) }
        for i in 0..<20 { try writer.writeFile(copying: try makeSource("DOC_\(i).pdf", bytes: 200 + i), type: .file, collectionId: nil) }
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let report = await InboxIngestor(group: group, importer: CoreAdapter(core)).ingest()
        XCTAssertEqual(report.imported.count, 50)
        XCTAssertEqual(report.failures.count, 0)
        XCTAssertEqual(report.imported.filter { $0.type == .image }.count, 20)
        XCTAssertEqual(report.imported.filter { $0.type == .movie }.count, 10)
        XCTAssertEqual(report.imported.filter { $0.type == .file }.count, 20)
        XCTAssertEqual(inboxFolders(), [])
        let favs = try await core.favorites(FavoriteQuery(limit: 1000))
        XCTAssertEqual(favs.filter { $0.kind == .image }.count, 20)
        XCTAssertEqual(favs.filter { $0.kind == .video }.count, 10)
        XCTAssertEqual(favs.filter { $0.kind == .file }.count, 20)
        XCTAssertEqual(Set(favs.map(\.title)).count, 50)
    }

    func testOddFileNamesSurviveTheWholeHandOver() async throws {
        // Case: files shared under awkward names: unicode, a leading ". ", separators, a 240-character
        // name whose cut lands on a space, a 150-character Chinese name, and 100 family emoji.
        // Expected: every one is imported (no failures, empty inbox) and titled with its cleaned name.
        let a189 = String(repeating: "a", count: 189)
        let table: [(String, String)] = [
            ("报价单 🎉 final.pdf", "报价单 🎉 final.pdf"),
            (". notes.txt", "notes.txt"),
            ("a:b/c.png", "a-b-c.png"),
            (a189 + " " + String(repeating: "b", count: 50), a189),
            (String(repeating: "课", count: 150) + ".png", String(repeating: "课", count: 150) + ".png"),
            (String(repeating: "👨‍👩‍👧", count: 100) + ".jpg", String(repeating: "👨‍👩‍👧", count: 31) + ".jpg"),
        ]
        for (given, _) in table {
            try writer.writeFile(copying: try makeSource("tmp.bin"), type: .file, originalFilename: given, collectionId: nil)
        }
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let report = await InboxIngestor(group: group, importer: CoreAdapter(core)).ingest()
        XCTAssertEqual(report.failures.map { "\($0.folder): \($0.error)" }, [], "no shared file may be lost")
        XCTAssertEqual(report.imported.count, table.count)
        XCTAssertEqual(inboxFolders(), [])
        let titles = Set(try await core.favorites(FavoriteQuery()).map(\.title))
        XCTAssertEqual(titles, Set(table.map(\.1)))
    }

    func testHugeSharedTextArrivesComplete() async throws {
        // Case: a 2,000,000-character text shared and ingested into the mock core.
        // Expected: one text favorite whose body has all 2,000,000 characters.
        let huge = String(repeating: "abcdefghij", count: 200_000)
        try writer.writeText(huge, title: "Long read", collectionId: nil)
        let core = MockCore(deviceName: "iPhone", kind: .iphone, seed: false)
        let report = await InboxIngestor(group: group, importer: CoreAdapter(core)).ingest()
        XCTAssertEqual(report.imported.count, 1)
        let body = try await core.favorite(id: report.imported[0].favoriteId).body
        XCTAssertEqual(body?.count, 2_000_000)
        XCTAssertEqual(body, huge)
    }
}

/// An `InboxImporting` that records every call (and every attempt), returns "fav-N" ids in order,
/// and can fail or pause on demand.
final class RecordingImporter: InboxImporting, @unchecked Sendable {
    enum Call: Equatable {
        case text(kind: FavoriteKind, title: String?, body: String, collection: String?)
        case file(folder: String, name: String, bytes: Int, title: String?, collection: String?)
    }

    private let lock = NSLock()
    private var _calls: [Call] = []
    private var _attempts: [String] = []
    private var next = 0
    private var held = false
    private var holders: [CheckedContinuation<Void, Never>] = []

    /// Errors thrown by the next attempts, in order (whatever the item).
    var failNext: [Error] = []
    /// Errors thrown whenever a text with that body is attempted.
    var failBodies: [String: Error] = [:]
    /// Collection ids the core answers with `notFound`.
    var missingCollections: Set<String> = []
    /// Bodies whose import pauses until `release()`.
    var holdBodies: Set<String> = []
    var alreadyIn: String?

    /// Successful calls, in order.
    var calls: [Call] { lock.withLock { _calls } }
    /// Every attempt, including failed ones: "text <body> in <collection>" / "file <name> in <collection>".
    var attempts: [String] { lock.withLock { _attempts } }
    var bodies: [String] {
        calls.compactMap { if case .text(_, _, let body, _) = $0 { return body } else { return nil } }
    }

    func waitUntilHeld(timeout: TimeInterval = 5) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if lock.withLock({ held }) { return true }
            try? await Task.sleep(for: .milliseconds(2))
        }
        return lock.withLock { held }
    }

    func release() {
        let waiting: [CheckedContinuation<Void, Never>] = lock.withLock { holdBodies = []; held = false; let h = holders; holders = []; return h }
        waiting.forEach { $0.resume() }
    }

    private func scriptedError(body: String?, collection: String?) -> Error? {
        lock.withLock {
            if !failNext.isEmpty { return failNext.removeFirst() }
            if let collection, missingCollections.contains(collection) { return CoreError.notFound }
            if let body, let e = failBodies[body] { return e }
            return nil
        }
    }

    private func nextId() -> String { lock.withLock { next += 1; return "fav-\(next)" } }

    func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String {
        lock.withLock { _attempts.append("text \(body) in \(collectionId ?? "Unsorted")") }
        if lock.withLock({ holdBodies.contains(body) }) {
            await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
                let resumeNow: Bool = lock.withLock {
                    guard holdBodies.contains(body) else { return true }
                    held = true
                    holders.append(c)
                    return false
                }
                if resumeNow { c.resume() }
            }
        }
        if let error = scriptedError(body: body, collection: collectionId) { throw error }
        lock.withLock { _calls.append(.text(kind: kind, title: title, body: body, collection: collectionId)) }
        return nextId()
    }

    func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult {
        lock.withLock { _attempts.append("file \(url.lastPathComponent) in \(collectionId ?? "Unsorted")") }
        if let error = scriptedError(body: nil, collection: collectionId) { throw error }
        let bytes = ((try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber)?.intValue ?? -1
        lock.withLock {
            _calls.append(.file(folder: url.deletingLastPathComponent().lastPathComponent, name: url.lastPathComponent, bytes: bytes,
                                title: title, collection: collectionId))
        }
        return SaveResult(favoriteId: nextId(), alreadyIn: alreadyIn)
    }
}
