import XCTest
import SQLite3
import PDFKit
import AppKit
import LocalPocketKit
import LocalPocketRustCore
@testable import LocalPocketMac

/// A miniature of Apple Notes' storage: NoteStore.sqlite with the Core Data tables the reader
/// uses, and the Accounts/<id>/Media|FallbackPDFs|FallbackImages folders.
final class FakeNotesStore {
    let root: URL
    private var db: OpaquePointer?
    let account: URL

    init() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("notes-store-\(UUID().uuidString)", isDirectory: true)
        account = root.appendingPathComponent("Accounts/ACCT-1", isDirectory: true)
        try FileManager.default.createDirectory(at: account, withIntermediateDirectories: true)
        XCTAssertEqual(sqlite3_open(root.appendingPathComponent("NoteStore.sqlite").path, &db), SQLITE_OK)
        exec("CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER PRIMARY KEY, Z_NAME VARCHAR)")
        exec("INSERT INTO Z_PRIMARYKEY VALUES (5, 'ICAttachment'), (11, 'ICMedia'), (12, 'ICNote')")
        // Numbered relationship columns, as Core Data writes them.
        exec("CREATE TABLE ZICCLOUDSYNCINGOBJECT (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZIDENTIFIER VARCHAR, ZTYPEUTI VARCHAR, ZMEDIA INTEGER, ZPARENTATTACHMENT INTEGER, ZPARENTATTACHMENT1 INTEGER, ZFILENAME VARCHAR, ZTITLE VARCHAR, ZNOTE INTEGER)")
    }

    deinit {
        sqlite3_close(db)
        try? FileManager.default.removeItem(at: root)
    }

    func exec(_ sql: String) { XCTAssertEqual(sqlite3_exec(db, sql, nil, nil, nil), SQLITE_OK, sql) }

    func q(_ s: String?) -> String { s.map { "'\($0.replacingOccurrences(of: "'", with: "''"))'" } ?? "NULL" }

    /// An attachment row; returns its Apple Events id (x-coredata://…/ICAttachment/p<pk>).
    @discardableResult
    func attachment(pk: Int, identifier: String, type: String, media: Int? = nil, parent: Int? = nil, parentColumn: String = "ZPARENTATTACHMENT1", title: String? = nil) -> String {
        exec("INSERT INTO ZICCLOUDSYNCINGOBJECT (Z_PK, Z_ENT, ZIDENTIFIER, ZTYPEUTI, ZMEDIA, \(parentColumn), ZTITLE) VALUES (\(pk), 5, \(q(identifier)), \(q(type)), \(media.map(String.init) ?? "NULL"), \(parent.map(String.init) ?? "NULL"), \(q(title)))")
        return "x-coredata://STORE-UUID/ICAttachment/p\(pk)"
    }

    func media(pk: Int, identifier: String, fileName: String?) {
        exec("INSERT INTO ZICCLOUDSYNCINGOBJECT (Z_PK, Z_ENT, ZIDENTIFIER, ZFILENAME) VALUES (\(pk), 11, \(q(identifier)), \(q(fileName)))")
    }

    /// A small real PNG (scan pages must be images for the combined PDF).
    func pngFile(_ rel: String) throws -> URL {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 20, pixelsHigh: 30, bitsPerSample: 8, samplesPerPixel: 4,
                                   hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let u = account.appendingPathComponent(rel)
        try FileManager.default.createDirectory(at: u.deletingLastPathComponent(), withIntermediateDirectories: true)
        try rep.representation(using: .png, properties: [:])!.write(to: u)
        return u
    }

    /// Writes a file at Accounts/ACCT-1/<rel>.
    @discardableResult
    func file(_ rel: String, _ bytes: String) throws -> URL {
        let u = account.appendingPathComponent(rel)
        try FileManager.default.createDirectory(at: u.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(bytes.utf8).write(to: u)
        return u
    }
}

/// Opens a FakeNotesStore like the app opens the real one.
@MainActor
final class FakeStorage: NotesStorage {
    var access = true
    let root: URL
    private(set) var opened = 0
    init(root: URL) { self.root = root }
    func hasAccess() -> Bool { access }
    func open() throws -> NotesAttachmentFiles {
        guard access else { throw NotesStorageError.noAccess }
        opened += 1
        return try NotesStoreSnapshot(root: root)
    }
}

// MARK: - The reader on a miniature store

/// The same file can be reported as /var/… or /private/var/…; compare one spelling.
private func norm(_ l: NotesAttachmentLookup) -> NotesAttachmentLookup {
    guard case .files(let fs) = l else { return l }
    return .files(fs.map { NotesAttachmentFile(url: URL(fileURLWithPath: $0.url.path.replacingOccurrences(of: "/private/var/", with: "/var/")), name: $0.name) })
}

@MainActor
final class NotesStorageReaderTests: XCTestCase {
    func testPDFAttachmentIsFoundInMediaWithItsName() throws {
        // Case: a PDF attachment → media row → Accounts/…/Media/<media id>/<generation>/<file name>.
        // Expected: that file, under its own name.
        let store = try FakeNotesStore()
        let id = store.attachment(pk: 81, identifier: "ATT-81", type: "com.adobe.pdf", media: 90)
        store.media(pk: 90, identifier: "MEDIA-90", fileName: "MPF statement.pdf")
        let file = try store.file("Media/MEDIA-90/1_GEN/MPF statement.pdf", "%PDF-1.4 statement")
        let snap = try NotesStoreSnapshot(root: store.root)
        defer { snap.close() }
        XCTAssertEqual(norm(snap.lookup(attachmentId: id)), norm(.files([NotesAttachmentFile(url: file, name: "MPF statement.pdf")])))
    }

    func testOlderLayoutWithoutAGenerationFolderAndOddFileName() throws {
        // Case: files directly in Media/<id>/ (small.txt and a larger photo.jpeg), neither named like
        // ZFILENAME "IMG_1.jpeg".
        // Expected: the largest file there (photo.jpeg), under the name "IMG_1.jpeg".
        let store = try FakeNotesStore()
        let id = store.attachment(pk: 7, identifier: "ATT-7", type: "public.jpeg", media: 8)
        store.media(pk: 8, identifier: "MEDIA-8", fileName: "IMG_1.jpeg")
        try store.file("Media/MEDIA-8/small.txt", "x")
        let big = try store.file("Media/MEDIA-8/photo.jpeg", String(repeating: "J", count: 500))
        let snap = try NotesStoreSnapshot(root: store.root)
        defer { snap.close() }
        XCTAssertEqual(norm(snap.lookup(attachmentId: id)), norm(.files([NotesAttachmentFile(url: big, name: "IMG_1.jpeg")])))
    }

    func testScanIsItsReadyPDF() throws {
        // Case: a scanned document (com.apple.paper.doc.scan), as current Notes writes them.
        // Expected: its FallbackPDF, one file, with a made-up name the import replaces.
        let store = try FakeNotesStore()
        let id = store.attachment(pk: 10, identifier: "SCAN-10", type: "com.apple.paper.doc.scan")
        let pdf = try store.file("FallbackPDFs/SCAN-10/1_GEN/Scan-10.pdf", "%PDF scan")
        try store.file("Previews/SCAN-10-1-192x256-0.png", "thumbnail")   // previews are never used
        let snap = try NotesStoreSnapshot(root: store.root)
        defer { snap.close() }
        XCTAssertEqual(norm(snap.lookup(attachmentId: id)), norm(.files([NotesAttachmentFile(url: pdf, name: "Scan.pdf", generic: true)])))
    }

    func testOlderScanWithAFallbackPDF() throws {
        // Case: an older scan (com.apple.notes.gallery, title "Passport") with a FallbackPDF.pdf.
        // Expected: that PDF, named "Scan.pdf" and marked generic.
        let store = try FakeNotesStore()
        let a = store.attachment(pk: 20, identifier: "GAL-20", type: "com.apple.notes.gallery", title: "Passport")
        let pdf = try store.file("FallbackPDFs/GAL-20/1_GEN/FallbackPDF.pdf", "%PDF scan")
        let snap = try NotesStoreSnapshot(root: store.root)
        defer { snap.close() }
        XCTAssertEqual(norm(snap.lookup(attachmentId: a)), norm(.files([NotesAttachmentFile(url: pdf, name: "Scan.pdf", generic: true)])))
    }

    func testOlderScanPagesBecomeOnePDF() throws {
        // Case: an older scan (gallery) without a PDF; its 2 pages are child image attachments
        // linked through either parent column.
        // Expected: one file, a 2-page PDF named "Scan.pdf" and marked generic; it is gone once the
        // snapshot is closed.
        let store = try FakeNotesStore()
        let a = store.attachment(pk: 30, identifier: "GAL-30", type: "com.apple.notes.gallery")
        store.attachment(pk: 31, identifier: "PG-31", type: "public.jpeg", media: 41, parent: 30, parentColumn: "ZPARENTATTACHMENT")
        store.attachment(pk: 32, identifier: "PG-32", type: "public.jpeg", media: 42, parent: 30, parentColumn: "ZPARENTATTACHMENT1")
        store.media(pk: 41, identifier: "M-41", fileName: "page1.png")
        store.media(pk: 42, identifier: "M-42", fileName: "page2.png")
        try store.pngFile("Media/M-41/1_G/page1.png")
        try store.pngFile("Media/M-42/1_G/page2.png")
        let snap = try NotesStoreSnapshot(root: store.root)
        guard case .files(let files) = snap.lookup(attachmentId: a) else { return XCTFail("no files") }
        XCTAssertEqual(files.count, 1)
        XCTAssertEqual(files[0].name, "Scan.pdf")
        XCTAssertTrue(files[0].generic)
        XCTAssertEqual(PDFDocument(url: files[0].url)?.pageCount, 2)
        snap.close()
        XCTAssertFalse(FileManager.default.fileExists(atPath: files[0].url.path), "the combined PDF lives in the snapshot's temporary folder")
    }

    func testOlderScanWaitsForAllItsPages() throws {
        // Expected: one page not downloaded → the whole scan waits (no half documents).
        let store = try FakeNotesStore()
        let a = store.attachment(pk: 30, identifier: "GAL-30", type: "com.apple.notes.gallery")
        store.attachment(pk: 31, identifier: "PG-31", type: "public.jpeg", media: 41, parent: 30)
        store.attachment(pk: 32, identifier: "PG-32", type: "public.jpeg", media: 42, parent: 30)
        store.media(pk: 41, identifier: "M-41", fileName: "page1.png")
        store.media(pk: 42, identifier: "M-42", fileName: "page2.png")
        try store.pngFile("Media/M-41/page1.png")
        let snap = try NotesStoreSnapshot(root: store.root)
        defer { snap.close() }
        XCTAssertEqual(snap.lookup(attachmentId: a), .notDownloaded)
    }

    func testDrawingIsOneImage() throws {
        // Case: a drawing with both a FallbackImage.png and a FallbackPDF.pdf.
        // Expected: only the image, named "Drawing.png" and marked generic.
        let store = try FakeNotesStore()
        let id = store.attachment(pk: 50, identifier: "DRW-50", type: "com.apple.paper")
        let png = try store.file("FallbackImages/DRW-50/1_G/FallbackImage.png", "png bytes")
        try store.file("FallbackPDFs/DRW-50/1_G/FallbackPDF.pdf", "%PDF drawing")
        let snap = try NotesStoreSnapshot(root: store.root)
        defer { snap.close() }
        XCTAssertEqual(norm(snap.lookup(attachmentId: id)), norm(.files([NotesAttachmentFile(url: png, name: "Drawing.png", generic: true)])))
    }

    func testMissingFilesTablesAndUnknownIds() throws {
        // Expected: a PDF whose file isn't downloaded → notDownloaded; a table, a link card or an
        // id that isn't an attachment → notAFile.
        let store = try FakeNotesStore()
        let pdf = store.attachment(pk: 60, identifier: "ATT-60", type: "com.adobe.pdf", media: 61)
        store.media(pk: 61, identifier: "MEDIA-61", fileName: "a.pdf")
        let table = store.attachment(pk: 62, identifier: "T-62", type: "com.apple.notes.table")
        let link = store.attachment(pk: 63, identifier: "L-63", type: "public.url")
        let tag = store.attachment(pk: 64, identifier: "H-64", type: "com.apple.notes.inlinetextattachment.hashtag")
        let scan = store.attachment(pk: 65, identifier: "GAL-65", type: "com.apple.notes.gallery")
        let audio = store.attachment(pk: 66, identifier: "AUD-66", type: "com.apple.m4a-audio")
        let newScan = store.attachment(pk: 67, identifier: "SCAN-67", type: "com.apple.paper.doc.scan")
        let snap = try NotesStoreSnapshot(root: store.root)
        defer { snap.close() }
        XCTAssertEqual(snap.lookup(attachmentId: pdf), .notDownloaded)
        XCTAssertEqual(snap.lookup(attachmentId: table), .notAFile)
        XCTAssertEqual(snap.lookup(attachmentId: link), .notAFile)
        XCTAssertEqual(snap.lookup(attachmentId: tag), .notAFile)
        XCTAssertEqual(snap.lookup(attachmentId: scan), .notDownloaded, "a scan with no PDF and no pages yet")
        XCTAssertEqual(snap.lookup(attachmentId: audio), .notDownloaded, "a recording that isn't on disk is reported, not ignored")
        XCTAssertEqual(snap.lookup(attachmentId: newScan), .notDownloaded)
        XCTAssertEqual(snap.lookup(attachmentId: "x-coredata://S/ICAttachment/p999"), .notAFile)
        XCTAssertEqual(snap.lookup(attachmentId: "garbage"), .notAFile)
        XCTAssertEqual(NotesStoreSnapshot.primaryKey("x-coredata://23418442/ICAttachment/p81"), 81)
    }

    func testWorksOnACopyAndLeavesNoCopyBehind() throws {
        // Expected: the store's files are untouched (same bytes); the temporary copy is removed on close.
        let store = try FakeNotesStore()
        store.attachment(pk: 1, identifier: "A", type: "com.adobe.pdf")
        let dbURL = store.root.appendingPathComponent("NoteStore.sqlite")
        let before = try Data(contentsOf: dbURL)
        let tmp = FileManager.default.temporaryDirectory
        let copiesBefore = try FileManager.default.contentsOfDirectory(atPath: tmp.path).filter { $0.hasPrefix("FaveShare-NoteStore-") }.count
        let snap = try NotesStoreSnapshot(root: store.root)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: tmp.path).filter { $0.hasPrefix("FaveShare-NoteStore-") }.count, copiesBefore + 1)
        snap.close()
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: tmp.path).filter { $0.hasPrefix("FaveShare-NoteStore-") }.count, copiesBefore)
        XCTAssertEqual(try Data(contentsOf: dbURL), before)
    }

    func testNoAccessOrNoStore() throws {
        // Expected: without Full Disk Access (unreadable folder) no access and open() refuses;
        // a folder without NoteStore.sqlite → noDatabase.
        let missing = FileManager.default.temporaryDirectory.appendingPathComponent("no-notes-\(UUID().uuidString)")
        let storage = AppleNotesStorage(root: missing)
        XCTAssertFalse(storage.hasAccess())
        XCTAssertThrowsError(try storage.open())
        try FileManager.default.createDirectory(at: missing, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: missing) }
        XCTAssertTrue(storage.hasAccess())
        XCTAssertThrowsError(try storage.open()) { XCTAssertEqual(($0 as? NotesStorageError)?.errorDescription, NotesStorageError.noDatabase.errorDescription) }
    }
}

// MARK: - Importing with Notes' storage (real core)

@MainActor
final class NotesStorageImportTests: XCTestCase {
    private var dir: URL!
    private var core: RustCore!
    private var notes: FakeNotes!
    private var store: FakeNotesStore!
    private var storage: FakeStorage!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-notes-storage-\(UUID().uuidString)", isDirectory: true)
        core = try RustCore.make(dataDirectory: dir, deviceName: "Test Mac", kind: .mac, profile: .desktop,
                                 secrets: InMemorySecretStore(), options: .init(networkAllowed: false, thumbnails: false, testMode: true))
        notes = FakeNotes()
        store = try FakeNotesStore()
        storage = FakeStorage(root: store.root)
    }

    override func tearDown() async throws {
        await core?.shutdown()
        core = nil
        store = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func model(storage: FakeStorage? = nil) -> NotesImportModel {
        NotesImportModel(core: core, source: notes, ledgerURL: dir.appendingPathComponent("notes-import.json"), storage: storage)
    }

    private func ready(_ m: NotesImportModel) async { m.begin(); await m.connect() }
    private func all() async throws -> [FavoriteSummary] { try await core.favorites(FavoriteQuery(limit: 1000)) }
    private func names() async throws -> [String] { try await core.collections().map(\.name).sorted() }

    /// The 扫描件 case: 2 notes that are only a PDF each, in a folder.
    private func pdfFolder() throws {
        for i in 1...2 {
            let a = store.attachment(pk: 80 + i, identifier: "ATT-\(i)", type: "com.adobe.pdf", media: 90 + i)
            store.media(pk: 90 + i, identifier: "MEDIA-\(i)", fileName: "Statement \(i).pdf")
            try store.file("Media/MEDIA-\(i)/1_G/Statement \(i).pdf", "%PDF statement \(i)")
            notes.add("scans", "Statement \(i)", "Statement \(i)\n\u{FFFC}", attachments: [(a, "Statement \(i)")])
        }
        _ = notes.folder("scans", "扫描件")
    }

    func testWithoutAccessNothingComesInAndNoEmptyCollectionIsMade() async throws {
        // Case: Full Disk Access off; notes are only PDFs Notes won't export.
        // Expected: no favorites, no "扫描件" collection, 2 notes reported as left in Notes.
        try pdfFolder()
        storage.access = false
        let m = model(storage: storage)
        await ready(m)
        XCTAssertTrue(m.storageAvailable)
        XCTAssertFalse(m.storageAccess)
        await m.startImport()
        XCTAssertEqual(m.summary.photosOnly, 2)
        XCTAssertFalse(m.summary.usedStorage)
        let count = try await all().count
        XCTAssertEqual(count, 0)
        let colls = try await names()
        XCTAssertEqual(colls, [], "no empty collection")
        XCTAssertEqual(storage.opened, 0, "storage never opened without access")
    }

    func testWithAccessThePDFsComeInAsFiles() async throws {
        // Expected: 2 PDF favorites named after the files, in collection 扫描件; nothing left.
        try pdfFolder()
        let m = model(storage: storage)
        await ready(m)
        XCTAssertTrue(m.storageAccess)
        await m.startImport()
        XCTAssertTrue(m.summary.usedStorage)
        XCTAssertEqual(m.summary.files, 2)
        XCTAssertEqual(m.summary.photosOnly, 0)
        XCTAssertEqual(m.summary.attachmentsLeft, 0)
        XCTAssertEqual(m.summary.created, 0, "no text favorite for a note that is only a PDF")
        let favs = try await all()
        XCTAssertEqual(Set(favs.map(\.title)), ["Statement 1.pdf", "Statement 2.pdf"])
        XCTAssertTrue(favs.allSatisfy { $0.kind == .file })
        let coll = try await core.collections().first { $0.name == "扫描件" }
        XCTAssertNotNil(coll)
        XCTAssertTrue(favs.allSatisfy { $0.collectionId == coll?.id })
        XCTAssertEqual(m.resultCollectionId, coll?.id)
    }

    func testTurningAccessOnLaterBringsInWhatWasLeft() async throws {
        // Case: first import without access (as already happened on this Mac), then again with it.
        // Expected: second run brings the 2 PDFs (notes count as unchanged); a third run adds nothing.
        try pdfFolder()
        storage.access = false
        let m = model(storage: storage)
        await ready(m)
        await m.startImport()
        storage.access = true
        let m2 = model(storage: storage)
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.unchanged, 2)
        XCTAssertEqual(m2.summary.files, 2)
        let afterSecond = try await all().count
        XCTAssertEqual(afterSecond, 2)
        let m3 = model(storage: storage)
        await ready(m3)
        await m3.startImport()
        XCTAssertEqual(m3.summary.files, 0)
        XCTAssertEqual(m3.summary.alreadyHere, 0, "nothing even tried: the ledger knows they are in")
        let afterThird = try await all().count
        XCTAssertEqual(afterThird, 2)
    }

    func testOldLedgerWithoutPendingListDoesNotDuplicate() async throws {
        // Case: a ledger written by build 9 (no pending list) for a note with text and a PDF;
        // the PDF had already come in another way.
        // Expected: the ledger file has no "pending"; alreadyHere 1, files 0; the favorites are just
        // the existing PDF and the text; Recently Deleted is empty; the PDF still has its file.
        let a = store.attachment(pk: 81, identifier: "ATT-1", type: "com.adobe.pdf", media: 91)
        store.media(pk: 91, identifier: "MEDIA-1", fileName: "Report.pdf")
        let file = try store.file("Media/MEDIA-1/Report.pdf", "%PDF report")
        let nid = notes.add("f", "Report", "Report\nSee attached\u{FFFC}", attachments: [(a, "Report")])
        _ = notes.folder("f", "Work")
        let existing = try await core.importFile(at: file, title: nil, collectionId: nil)
        let text = try await core.createText(title: "Report", body: "See attached", kind: .text, collectionId: nil)
        let ledger = NotesImportLedger(url: dir.appendingPathComponent("notes-import.json"))
        ledger[nid] = .init(favoriteId: text, modified: Date(timeIntervalSince1970: 1_700_000_000))
        ledger.save()
        let raw = try String(contentsOf: ledger.url, encoding: .utf8)
        XCTAssertFalse(raw.contains("pending"), "written like the old format")

        let m = model(storage: storage)
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.alreadyHere, 1)
        XCTAssertEqual(m.summary.files, 0)
        let favs = try await all()
        XCTAssertEqual(Set(favs.map(\.id)), [existing.favoriteId, text], "no second copy")
        let trash = try await core.trash()
        XCTAssertEqual(trash.count, 0, "the duplicate is gone for good, not in Recently Deleted")
        let detail = try await core.favorite(id: existing.favoriteId)
        XCTAssertNotNil(detail.fileURL, "the original keeps its file")
    }

    func testAttachmentNotDownloadedIsTriedAgainLater() async throws {
        // Case: a note with text and a PDF iCloud hasn't downloaded yet.
        // Expected: text comes in; 1 attachment left "not on this Mac yet"; once the file is
        // there, the next import brings it.
        let a = store.attachment(pk: 81, identifier: "ATT-1", type: "com.adobe.pdf", media: 91)
        store.media(pk: 91, identifier: "MEDIA-1", fileName: "Contract.pdf")
        notes.add("f", "Lease", "Lease\nSigned copy\u{FFFC}", attachments: [(a, "Contract")])
        _ = notes.folder("f", "Home")
        let m = model(storage: storage)
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.created, 1)
        XCTAssertEqual(m.summary.attachmentsLeft, 1)
        try store.file("Media/MEDIA-1/Contract.pdf", "%PDF contract")
        let m2 = model(storage: storage)
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.files, 1)
        XCTAssertEqual(m2.summary.attachmentsLeft, 0)
        let titles = try await all().map(\.title).sorted()
        XCTAssertEqual(titles, ["Contract.pdf", "Lease"])
    }

    func testScansDrawingsAndTablesInOneNote() async throws {
        // Case: text + a scan (FallbackPDF) + a drawing + a table.
        // Expected: text, the scan PDF and the drawing image come in, named after the note
        // ("Trip.pdf", "Trip 2.png"); the table isn't a file and isn't counted as left behind; the
        // embedded copy of an image in the body isn't doubled.
        let scan = store.attachment(pk: 20, identifier: "GAL-20", type: "com.apple.notes.gallery", title: "Receipt")
        try store.file("FallbackPDFs/GAL-20/FallbackPDF.pdf", "%PDF receipt")
        let drawing = store.attachment(pk: 50, identifier: "DRW-50", type: "com.apple.paper")
        try store.file("FallbackImages/DRW-50.png", "drawing png")
        let table = store.attachment(pk: 60, identifier: "T-60", type: "com.apple.notes.table")
        let png = Data([0x89, 0x50, 0x4E, 0x47, 9, 9])
        notes.add("f", "Trip", "Trip\nCosts\u{FFFC}\u{FFFC}\u{FFFC}", html: "<img src=\"data:image/png;base64,\(png.base64EncodedString())\">",
                  attachments: [(scan, ""), (drawing, ""), (table, "")])
        _ = notes.folder("f", "Travel")
        let m = model(storage: storage)
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.created, 1)
        XCTAssertEqual(m.summary.files, 2)
        XCTAssertEqual(m.summary.images, 0, "the body copy isn't imported when the attachments are")
        XCTAssertEqual(m.summary.attachmentsLeft, 0)
        let titles = try await all().map(\.title).sorted()
        XCTAssertEqual(titles, ["Trip", "Trip 2.png", "Trip.pdf"])
    }

    func testNoteWithOnlyAnEmptyTableIsEmpty() async throws {
        // Case: a note with only an empty table (as several on this Mac), and one with only a
        // recording that isn't on disk.
        // Expected: empty 1, photosOnly 1, created 0; no collection is made.
        let table = store.attachment(pk: 70, identifier: "T-70", type: "com.apple.notes.table")
        let audio = store.attachment(pk: 71, identifier: "A-71", type: "com.apple.m4a-audio")
        notes.add("f", "Plan", "Plan\n\u{FFFC}", html: "<table><tr><td><br></td><td><br></td></tr></table>", attachments: [(table, "")])
        notes.add("f", "Voice", "Voice\n\u{FFFC}", attachments: [(audio, "")])
        _ = notes.folder("f", "Misc")
        let m = model(storage: storage)
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.empty, 1)
        XCTAssertEqual(m.summary.photosOnly, 1)
        XCTAssertEqual(m.summary.created, 0)
        let colls = try await names()
        XCTAssertEqual(colls, [], "nothing landed: no collection")
    }

    func testScanOnlyNotesComeInNamedAfterTheNote() async throws {
        // The 强积金 case: notes that are one scan each (com.apple.paper.doc.scan, ready PDF).
        // Expected: one PDF per note, named after the note, in collection 强积金; no text favorites.
        for i in 1...3 {
            let a = store.attachment(pk: 100 + i, identifier: "SCAN-\(i)", type: "com.apple.paper.doc.scan")
            try store.file("FallbackPDFs/SCAN-\(i)/1_G/Scan.pdf", "%PDF statement \(i)")
            notes.add("mpf", "强积金 \(i)", "强积金 \(i)\n\u{FFFC}", attachments: [(a, "")])
        }
        _ = notes.folder("mpf", "强积金")
        let m = model(storage: storage)
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.files, 3)
        XCTAssertEqual(m.summary.created, 0)
        XCTAssertEqual(m.summary.photosOnly, 0)
        let favs = try await all()
        XCTAssertEqual(favs.map(\.title).sorted(), ["强积金 1.pdf", "强积金 2.pdf", "强积金 3.pdf"])
        let mpf = try await core.collections().first { $0.name == "强积金" }
        XCTAssertTrue(favs.allSatisfy { $0.collectionId == mpf?.id && $0.kind == .file })
    }

    func testUntickingStorageBehavesLikeNoAccess() async throws {
        // Case: access on but "Also bring in PDFs, photos and scans" unticked.
        // Expected: storage never opened; notes reported as left in Notes.
        try pdfFolder()
        let m = model(storage: storage)
        await ready(m)
        m.useStorage = false
        await m.startImport()
        XCTAssertEqual(storage.opened, 0)
        XCTAssertEqual(m.summary.photosOnly, 2)
        XCTAssertFalse(m.summary.usedStorage)
    }

    func testAccessIsCheckedOnlyInsideTheImport() async throws {
        // Expected: making the model or opening the intro doesn't look at Notes' storage; the
        // check happens after Continue (folder list) and on demand.
        let m = model(storage: storage)
        XCTAssertFalse(m.storageAccess)
        m.begin()
        XCTAssertFalse(m.storageAccess, "intro: not checked yet")
        await m.connect()
        XCTAssertTrue(m.storageAccess)
        storage.access = false
        m.refreshStorageAccess()
        XCTAssertFalse(m.storageAccess)
    }

    func testAppStoreBuildHasNoStorage() async throws {
        // Case: the App Store build: a model with no Notes storage, connected.
        // Expected: storage not available and no storage access.
        let m = model(storage: nil)
        await ready(m)
        XCTAssertFalse(m.storageAvailable)
        XCTAssertFalse(m.storageAccess)
    }
}
