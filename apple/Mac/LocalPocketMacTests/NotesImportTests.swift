import XCTest
import AppKit
import LocalPocketKit
import LocalPocketRustCore
@testable import LocalPocketMac

/// Apple Notes stand-in: folders and notes in memory, attachments that "export" only when given bytes.
@MainActor
final class FakeNotes: NotesSource {
    var access: NotesAccess = .granted
    var folderList: [NotesFolder] = []
    var notesBy: [String: [NotesNote]] = [:]
    /// Attachment id → bytes Notes exports; any other attachment fails like a photo does.
    var exportable: [String: Data] = [:]
    var foldersError: Error?
    var pageErrors: [String: Error] = [:]
    private(set) var pageCalls: [(folder: String, start: Int, count: Int)] = []
    /// Runs before each page is returned (e.g. to press Stop).
    var beforePage: ((Int) -> Void)?

    func requestAccess() async -> NotesAccess { access }

    func folders() throws -> [NotesFolder] {
        if let foldersError { throw foldersError }
        return folderList
    }

    func notes(inFolder id: String, from start: Int, count: Int) throws -> [NotesNote] {
        pageCalls.append((id, start, count))
        beforePage?(pageCalls.count)
        if let e = pageErrors[id] { throw e }
        let all = notesBy[id] ?? []
        guard start - 1 < all.count else { return [] }
        return Array(all[(start - 1)..<min(all.count, start - 1 + count)])
    }

    func saveAttachment(id: String, to url: URL) -> Bool {
        guard let d = exportable[id] else { return false }
        return (try? d.write(to: url)) != nil
    }

    // Building blocks
    func folder(_ id: String, _ name: String, parent: String? = nil, account: String = "icloud", accountName: String = "iCloud") -> NotesFolder {
        let f = NotesFolder(id: id, name: name, parentId: parent, accountId: account, accountName: accountName, noteCount: notesBy[id]?.count ?? 0)
        folderList.append(f)
        return f
    }

    @discardableResult
    func add(_ folder: String, _ name: String, _ text: String, id: String? = nil, locked: Bool = false, html: String = "",
             modified: Date = Date(timeIntervalSince1970: 1_700_000_000), attachments: [(String, String)] = []) -> String {
        let nid = id ?? "note-\(folder)-\((notesBy[folder]?.count ?? 0) + 1)"
        var n = NotesNote(id: nid, name: name, plaintext: text, html: html, locked: locked,
                          created: Date(timeIntervalSince1970: 1_600_000_000), modified: modified)
        n.attachmentIds = attachments.map(\.0)
        n.attachmentNames = attachments.map(\.1)
        notesBy[folder, default: []].append(n)
        if let i = folderList.firstIndex(where: { $0.id == folder }) { folderList[i].noteCount = notesBy[folder]!.count }
        return nid
    }

    func edit(_ folder: String, _ noteId: String, text: String, modified: Date) {
        guard let i = notesBy[folder]?.firstIndex(where: { $0.id == noteId }) else { return }
        notesBy[folder]![i].plaintext = text
        notesBy[folder]![i].modified = modified
    }
}

// MARK: - Note text rules (no core)

final class NoteTextTests: XCTestCase {
    func testCleanDropsTheTitleLineAndAttachmentMarks() {
        // Case: Notes' plain text repeats the title as line 1 and puts U+FFFC where an image sits.
        // Expected: title "Shopping", text without the title line, the marks or trailing spaces.
        let r = NoteText.clean(name: "Shopping", plaintext: "Shopping\nMilk\u{FFFC}\nEggs  \n\n")
        XCTAssertEqual(r.title, "Shopping")
        XCTAssertEqual(r.body, "Milk\nEggs")
    }

    func testCleanKeepsTheFirstLineWhenItIsNotTheTitle() {
        // Expected: nothing dropped when line 1 differs from the name.
        XCTAssertEqual(NoteText.clean(name: "Trip", plaintext: "Flights\nBA 123").body, "Flights\nBA 123")
    }

    func testTitleOnlyNoteHasNoTextOfItsOwn() {
        // Expected: empty text (the importer then saves the title as the text).
        XCTAssertEqual(NoteText.clean(name: "Buy milk", plaintext: "Buy milk").body, "")
    }

    func testCleanNormalisesLineBreaksAndLeadingBlankLines() {
        // Case: CR LF, CR, U+2028 and blank lines before the title.
        // Expected: plain \n line breaks; title line still recognised.
        XCTAssertEqual(NoteText.clean(name: "", plaintext: "A\r\nB\u{2028}C\rD").body, "A\nB\nC\nD")
        XCTAssertEqual(NoteText.clean(name: "Title", plaintext: "\n\n Title \nBody").body, "Body")
        XCTAssertEqual(NoteText.clean(name: "  Spaced  ", plaintext: "Spaced\nx").title, "Spaced")
    }

    func testTablesBecomeTextRows() {
        // Case: Notes' HTML for a 2×3 table with markup, entities and an empty cell.
        // Expected: one line per row, cells joined by " | ", entities decoded, empty cells kept.
        let html = """
        <div>Fees</div><div><object><table cellspacing="0"><tbody>
        <tr><td valign="top"><div><b>Item</b></div></td><td><div>Cost&nbsp;(HK$)</div></td><td><div>Note</div></td></tr>
        <tr><td><div>MPF &amp; tax</div></td><td><div>1,500</div></td><td></td></tr>
        </tbody></table></object></div><table><tr><td>&#20013;&#x6587;</td></tr></table>
        """
        XCTAssertEqual(NoteText.tableText(html: html), "Item | Cost (HK$) | Note\nMPF & tax | 1,500 | \n\n中文")
        XCTAssertEqual(NoteText.tableText(html: "<div>no table</div>"), "")
    }

    func testTablesAreAddedToTheTextOnlyWhenMissing() {
        // Case: a one-row table "A | B" added to an empty text, to "Intro", to a text that already has
        // A and B, and HTML with no table added to "Intro".
        // Expected: "A | B"; "Intro\n\nA | B"; the text unchanged; "Intro".
        let html = "<table><tr><td>A</td><td>B</td></tr></table>"
        XCTAssertEqual(NoteText.withTables(body: "", html: html), "A | B", "a note that is only a table")
        XCTAssertEqual(NoteText.withTables(body: "Intro", html: html), "Intro\n\nA | B")
        XCTAssertEqual(NoteText.withTables(body: "A and B already here", html: html), "A and B already here", "not doubled")
        XCTAssertEqual(NoteText.withTables(body: "Intro", html: "<div>x</div>"), "Intro")
    }

    func testKindIsLinkOnlyForASingleURL() {
        // Case: a URL with a query, a URL with spaces around it, "see https://example.com", and code.
        // Expected: the two bare URLs are links; the sentence and the code are text.
        XCTAssertEqual(NoteText.kind("https://example.com/a?b=1"), .link)
        XCTAssertEqual(NoteText.kind("  https://example.com \n"), .link)
        XCTAssertEqual(NoteText.kind("see https://example.com"), .text)
        XCTAssertEqual(NoteText.kind("let x = { a: 1 };"), .text, "notes are never guessed as code")
    }

    func testInlineImagesAreDecodedFromDataURLs() {
        // Case: a PNG and a JPEG as data URLs, a web image and a broken one.
        // Expected: two images (png, jpg) with the exact bytes; the others ignored.
        let png = Data([0x89, 0x50, 0x4E, 0x47, 1, 2, 3]), jpg = Data([0xFF, 0xD8, 0xFF, 9, 8])
        let html = """
        <div><img src="data:image/png;base64,\(png.base64EncodedString())"></div>
        <img alt="x" src='data:image/jpeg;base64,\(jpg.base64EncodedString())'/>
        <img src="https://example.com/a.png"><img src="data:image/png;base64,@@@">
        """
        let imgs = NoteText.inlineImages(html: html)
        XCTAssertEqual(imgs.map(\.ext), ["png", "jpg"])
        XCTAssertEqual(imgs.map(\.data), [png, jpg])
        XCTAssertTrue(NoteText.inlineImages(html: "<div>no images</div>").isEmpty)
    }

    func testFileNamesAreSafe() {
        // Case: file names "a/b:c", "  ", "..hidden" and 150 "a"s followed by ".pdf".
        // Expected: "a b c"; the fallback "Note"; "hidden"; the long name is at most 100 characters and
        // still ends in ".pdf".
        XCTAssertEqual(NoteText.fileName("a/b:c", fallback: "x"), "a b c")
        XCTAssertEqual(NoteText.fileName("  ", fallback: "Note"), "Note")
        XCTAssertEqual(NoteText.fileName("..hidden", fallback: "x"), "hidden")
        let long = NoteText.fileName(String(repeating: "a", count: 150) + ".pdf", fallback: "x")
        XCTAssertLessThanOrEqual(long.count, 100)
        XCTAssertTrue(long.hasSuffix(".pdf"))
    }

    func testRecentlyDeletedIsRecognisedInEveryLanguage() {
        // Case: Recently Deleted in English, Simplified and Traditional Chinese, Japanese, German (with
        // spaces) and French; also "Recipes" and "Deleted".
        // Expected: all six are Recently Deleted; "Recipes" and "Deleted" are not.
        for n in ["Recently Deleted", "最近删除", "最近刪除", "最近削除した項目", " Zuletzt gelöscht ", "Suppr. récentes"] {
            XCTAssertTrue(NoteText.isRecentlyDeleted(n), n)
        }
        XCTAssertFalse(NoteText.isRecentlyDeleted("Recipes"))
        XCTAssertFalse(NoteText.isRecentlyDeleted("Deleted"))
    }

    func testAppleScriptStringsAreEscaped() {
        // Case: the string a"b\c and a folder id x-coredata://X/ICFolder/p2.
        // Expected: quoted as "a\"b\\c" and "x-coredata://X/ICFolder/p2".
        XCTAssertEqual(AppleNotesSource.quoted(#"a"b\c"#), #""a\"b\\c""#)
        XCTAssertEqual(AppleNotesSource.quoted("x-coredata://X/ICFolder/p2"), "\"x-coredata://X/ICFolder/p2\"")
    }

    @MainActor
    func testFolderTreeOrderDepthAndDefaults() {
        // Case: Home › Garden, a folder whose parent isn't listed, Recently Deleted, an empty folder.
        // Expected: parents before children with depth; unknown parent at the top; Recently Deleted
        // and empty folders unticked; everything else ticked.
        func f(_ id: String, _ name: String, _ parent: String? = nil, _ n: Int = 1) -> NotesFolder {
            NotesFolder(id: id, name: name, parentId: parent, accountId: "a", accountName: "iCloud", noteCount: n)
        }
        let rows = NotesImportModel.tree([f("g", "Garden", "h"), f("h", "Home"), f("o", "Orphan", "missing"),
                                          f("d", "Recently Deleted", nil, 4), f("e", "Empty", nil, 0)])
        XCTAssertEqual(rows.map(\.id), ["h", "g", "o", "d", "e"])
        XCTAssertEqual(rows.map(\.depth), [0, 1, 0, 0, 0])
        XCTAssertEqual(rows.map(\.selected), [true, true, true, false, false])
    }
}

// MARK: - Importing into the real core

@MainActor
final class NotesImportTests: XCTestCase {
    private var dir: URL!
    private var core: RustCore!
    private var notes: FakeNotes!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-notes-tests-\(UUID().uuidString)", isDirectory: true)
        core = try RustCore.make(dataDirectory: dir, deviceName: "Test Mac", kind: .mac, profile: .desktop,
                                 secrets: InMemorySecretStore(), options: .init(networkAllowed: false, thumbnails: false, testMode: true))
        notes = FakeNotes()
    }

    override func tearDown() async throws {
        await core?.shutdown()
        core = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func model() -> NotesImportModel {
        NotesImportModel(core: core, source: notes, ledgerURL: dir.appendingPathComponent("notes-import.json"))
    }

    /// Opens the sheet, connects and lists folders, like the person clicking Continue.
    private func ready(_ m: NotesImportModel) async {
        m.begin()
        await m.connect()
    }

    private func all() async throws -> [FavoriteSummary] {
        try await core.favorites(FavoriteQuery(limit: 1000))
    }

    private func collection(_ name: String) async throws -> CollectionInfo? {
        try await core.collections().first { $0.name == name }
    }

    private func png() -> Data {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 2, pixelsHigh: 2, bitsPerSample: 8, samplesPerPixel: 4,
                                   hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        return rep.representation(using: .png, properties: [:])!
    }

    func testFoldersBecomeCollectionsAndNotesBecomeFavorites() async throws {
        // Case: Recipes (notes "Soup" and "Bread") and Work (a note "Docs" that is a link).
        // Expected: 3 notes chosen; done with created 3 and 2 new collections, no result collection;
        // Recipes and Work exist, Recipes is Only me; favorites "Soup", "Bread", "Docs"; "Soup" is in
        // Recipes with text "Carrots\nLeeks"; "Docs" is a link in Work.
        notes.add("r", "Soup", "Soup\nCarrots\nLeeks")
        notes.add("r", "Bread", "Bread\nFlour, water")
        notes.add("w", "Docs", "Docs\nhttps://example.com/docs")
        _ = notes.folder("r", "Recipes"); _ = notes.folder("w", "Work")
        let m = model()
        await ready(m)
        XCTAssertEqual(m.phase, .choose)
        XCTAssertEqual(m.selectedNoteCount, 3)
        await m.startImport()

        XCTAssertEqual(m.phase, .done)
        XCTAssertEqual(m.summary.created, 3)
        XCTAssertEqual(m.summary.collectionsCreated, 2)
        XCTAssertEqual(m.done, 3)
        XCTAssertNil(m.resultCollectionId, "two collections: show All")
        let recipes = try await collection("Recipes"), work = try await collection("Work")
        XCTAssertNotNil(recipes); XCTAssertNotNil(work)
        XCTAssertEqual(recipes?.team, false, "new collections are Only me")
        let favs = try await all()
        XCTAssertEqual(Set(favs.map(\.title)), ["Soup", "Bread", "Docs"])
        let soup = try XCTUnwrap(favs.first { $0.title == "Soup" })
        XCTAssertEqual(soup.collectionId, recipes?.id)
        let soupDetail = try await core.favorite(id: soup.id)
        XCTAssertEqual(soupDetail.body, "Carrots\nLeeks")
        let docs = try XCTUnwrap(favs.first { $0.title == "Docs" })
        XCTAssertEqual(docs.kind, .link)
        XCTAssertEqual(docs.collectionId, work?.id)
    }

    func testExistingCollectionWithTheSameNameIsReused() async throws {
        // Expected: "recipes" (any case, spaces) is reused; no new collection.
        let existing = try await core.createCollection(name: "recipes", parentId: nil)
        notes.add("r", "Soup", "Soup\nCarrots")
        _ = notes.folder("r", " Recipes ")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.collectionsCreated, 0)
        let v1 = try await core.collections().count
        XCTAssertEqual(v1, 1)
        let v2 = try await all().first?.collectionId
        XCTAssertEqual(v2, existing)
        XCTAssertEqual(m.resultCollectionId, existing, "one collection: Show Favorites opens it")
    }

    func testNestedFolderGoesInsideItsParentsCollection() async throws {
        // Case: Home › Garden, both chosen.
        // Expected: Garden is a collection inside Home.
        notes.add("h", "Bills", "Bills\nWater")
        notes.add("g", "Roses", "Roses\nPrune in March")
        _ = notes.folder("h", "Home"); _ = notes.folder("g", "Garden", parent: "h")
        let m = model()
        await ready(m)
        await m.startImport()
        let home = try await collection("Home"), garden = try await collection("Garden")
        XCTAssertEqual(garden?.parentId, home?.id)
        XCTAssertNotNil(home?.id)
    }

    func testNestedFolderAloneGoesToTheTopLevel() async throws {
        // Case: Home › Garden, only Garden chosen.
        // Expected: Garden at the top level; no Home collection made; 1 favorite.
        notes.add("h", "Bills", "Bills\nWater")
        notes.add("g", "Roses", "Roses\nPrune in March")
        _ = notes.folder("h", "Home"); _ = notes.folder("g", "Garden", parent: "h")
        let m = model()
        await ready(m)
        m.rows[0].selected = false
        await m.startImport()
        let v3 = try await collection("Home")
        XCTAssertNil(v3)
        let v4 = try await collection("Garden")?.parentId
        XCTAssertNil(v4)
        let v5 = try await all().count
        XCTAssertEqual(v5, 1)
    }

    func testEverythingIntoUnsortedOrOneCollection() async throws {
        // Case: folders A and B with one note each; folders as collections off, target Unsorted.
        // Expected: no collections, no favorite in a collection, 2 unsorted, no result collection.
        notes.add("a", "One", "One\nx"); notes.add("b", "Two", "Two\ny")
        _ = notes.folder("a", "A"); _ = notes.folder("b", "B")
        let m = model()
        await ready(m)
        m.foldersAsCollections = false
        await m.startImport()
        let v6 = try await core.collections().count
        XCTAssertEqual(v6, 0)
        let v7 = try await all().compactMap(\.collectionId)
        XCTAssertEqual(v7, [])
        let counts = try await core.counts()
        XCTAssertEqual(counts.unsorted, 2)
        XCTAssertNil(m.resultCollectionId)

        // Case: then a third note "Three" into the existing collection "Kit".
        // Expected: created 1, unchanged 2; "Three" is the only favorite in Kit; the result is Kit.
        let kit = try await core.createCollection(name: "Kit", parentId: nil)
        notes.add("a", "Three", "Three\nz")
        let m2 = model()
        await ready(m2)
        m2.foldersAsCollections = false
        m2.targetCollectionId = kit
        await m2.startImport()
        XCTAssertEqual(m2.summary.created, 1)
        XCTAssertEqual(m2.summary.unchanged, 2)
        let v8 = try await all().filter { $0.collectionId == kit }.map(\.title)
        XCTAssertEqual(v8, ["Three"])
        XCTAssertEqual(m2.resultCollectionId, kit)
    }

    func testLockedEmptyAndTitleOnlyNotes() async throws {
        // Expected: locked skipped and counted; a note with no name and no text skipped as empty;
        // a title-only note saved with its title as the text.
        notes.add("f", "Secret", "", locked: true)
        notes.add("f", "", "  \n ")
        notes.add("f", "Buy milk", "Buy milk")
        _ = notes.folder("f", "Notes")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.locked, 1)
        XCTAssertEqual(m.summary.empty, 1)
        XCTAssertEqual(m.summary.created, 1)
        let v9 = try await all().first
        let fav = try XCTUnwrap(v9)
        XCTAssertEqual(fav.title, "Buy milk")
        let v10 = try await core.favorite(id: fav.id).body
        XCTAssertEqual(v10, "Buy milk")
    }

    func testImportingAgainSkipsUnchangedAndUpdatesChangedNotes() async throws {
        // Case: import "Soup" and "Bread", edit "Soup" in Notes (later date), import again with a new
        // model (ledger read back from disk).
        // Expected: 2 favorites after the first import; then created 0, updated 1, unchanged 1, no
        // new collection; the same 2 favorite ids; "Soup" now has text "Carrots and leeks".
        let soup = notes.add("r", "Soup", "Soup\nCarrots")
        notes.add("r", "Bread", "Bread\nFlour")
        _ = notes.folder("r", "Recipes")
        let m = model()
        await ready(m)
        await m.startImport()
        let before = try await all()
        XCTAssertEqual(before.count, 2)

        notes.edit("r", soup, text: "Soup\nCarrots and leeks", modified: Date(timeIntervalSince1970: 1_700_000_600))
        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.created, 0)
        XCTAssertEqual(m2.summary.updated, 1)
        XCTAssertEqual(m2.summary.unchanged, 1)
        XCTAssertEqual(m2.summary.collectionsCreated, 0)
        let after = try await all()
        XCTAssertEqual(Set(after.map(\.id)), Set(before.map(\.id)), "same favorites, none added")
        let fav = try XCTUnwrap(after.first { $0.title == "Soup" })
        let v11 = try await core.favorite(id: fav.id).body
        XCTAssertEqual(v11, "Carrots and leeks")
    }

    func testFavoriteDeletedInFaveShareIsNotBroughtBack() async throws {
        // Case: delete the imported favorite; import again unchanged, then after editing the note.
        // Expected: never re-created; the edit is reported as "deleted in FaveShare".
        let soup = notes.add("r", "Soup", "Soup\nCarrots")
        _ = notes.folder("r", "Recipes")
        let m = model()
        await ready(m)
        await m.startImport()
        let v12 = try await all().first?.id
        let id = try XCTUnwrap(v12)
        try await core.delete(ids: [id])

        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.unchanged, 1)
        let v13 = try await all().count
        XCTAssertEqual(v13, 0)

        notes.edit("r", soup, text: "Soup\nMore", modified: Date(timeIntervalSince1970: 1_700_009_000))
        let m3 = model()
        await ready(m3)
        await m3.startImport()
        XCTAssertEqual(m3.summary.deletedHere, 1)
        XCTAssertEqual(m3.summary.created, 0)
        let v14 = try await all().count
        XCTAssertEqual(v14, 0)
        let v15 = try await core.trash().map(\.id)
        XCTAssertEqual(v15, [id], "still in Recently Deleted")
    }

    func testTableOnlyNoteComesInAsText() async throws {
        // Case: a note whose only content is a table (Notes' plain text has just the title).
        // Expected: a text favorite with the table rows; not counted as "only photos or scans".
        notes.add("f", "Fees", "Fees\n\u{FFFC}", html: "<div>Fees</div><table><tr><td>Rent</td><td>9,800</td></tr></table>",
                  attachments: [("table-1", "")])
        _ = notes.folder("f", "Home")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.created, 1)
        XCTAssertEqual(m.summary.photosOnly, 0)
        XCTAssertEqual(m.summary.attachmentsLeft, 1, "without Notes' storage the table attachment can't be told apart from a photo")
        let first = try await all().first
        let fav = try XCTUnwrap(first)
        let body = try await core.favorite(id: fav.id).body
        XCTAssertEqual(body, "Rent | 9,800")
    }

    func testNoteThatBroughtNothingBeforeGetsItsTextNow() async throws {
        // Case: a ledger entry from build 9 for a table-only note (nothing came in then).
        // Expected: the next import creates its text favorite, once; the run after adds nothing.
        let nid = notes.add("f", "Fees", "Fees\n\u{FFFC}", html: "<table><tr><td>Rent</td><td>9,800</td></tr></table>",
                            attachments: [("table-1", "")])
        _ = notes.folder("f", "Home")
        let ledger = NotesImportLedger(url: dir.appendingPathComponent("notes-import.json"))
        ledger[nid] = .init(favoriteId: nil, modified: Date(timeIntervalSince1970: 1_700_000_000))
        ledger.save()
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.created, 1)
        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.created, 0)
        XCTAssertEqual(m2.summary.unchanged, 1)
        let count = try await all().count
        XCTAssertEqual(count, 1)
    }

    func testLargeFolderIsReadPageByPage() async throws {
        // Case: one folder with 120 notes.
        // Expected: pages read from 1, 51 and 101; created 120, done 120 of 120; 120 favorites.
        for i in 1...120 { notes.add("big", "N\(i)", "N\(i)\nbody \(i)") }
        _ = notes.folder("big", "Big")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(notes.pageCalls.map(\.start), [1, 51, 101])
        XCTAssertEqual(m.summary.created, 120)
        XCTAssertEqual(m.done, 120)
        XCTAssertEqual(m.total, 120)
        let v16 = try await all().count
        XCTAssertEqual(v16, 120)
    }

    func testStopKeepsWhatWasImportedAndTheNextImportContinues() async throws {
        // Case: 120 notes; Stop while page 2 is being read; then import again.
        // Expected: phase done, created 50, done 50, 50 favorites; the second import creates 70 and
        // leaves 50 unchanged: 120 favorites with 120 different titles.
        for i in 1...120 { notes.add("big", "N\(i)", "N\(i)\nbody \(i)") }
        _ = notes.folder("big", "Big")
        let m = model()
        await ready(m)
        notes.beforePage = { [weak m] call in if call == 2 { m?.cancel() } }
        await m.startImport()
        XCTAssertEqual(m.phase, .done)
        XCTAssertEqual(m.summary.created, 50)
        XCTAssertEqual(m.done, 50)
        let v17 = try await all().count
        XCTAssertEqual(v17, 50)

        notes.beforePage = nil
        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.created, 70)
        XCTAssertEqual(m2.summary.unchanged, 50)
        let v18 = try await all().count
        XCTAssertEqual(v18, 120)
        let v19 = try await all().map(\.title)
        XCTAssertEqual(Set(v19).count, 120)
    }

    func testEmbeddedImagesAndExportableAttachments() async throws {
        // Case: a note with text, an embedded PNG and 3 attachments of which Notes exports 1 (a
        // .docx); a second note that is only a photo Notes won't export.
        // Expected: text favorite + image favorite + file favorite in the same collection;
        // attachmentsLeft = 3 - 1 exported - 1 image = 1; the photo-only note makes no favorite and
        // is counted once, as photosOnly (its photo is not counted again in attachmentsLeft).
        let image = png()
        notes.add("t", "Trip", "Trip\nPacking list\u{FFFC}",
                  html: "<div>Trip</div><img src=\"data:image/png;base64,\(image.base64EncodedString())\">",
                  attachments: [("att-1", "Itinerary.docx"), ("att-2", "IMG_1.HEIC"), ("att-3", "")])
        notes.add("t", "Photo", "Photo\n\u{FFFC}", attachments: [("att-9", "IMG_9.HEIC")])
        notes.exportable["att-1"] = Data("PK\u{3}\u{4} fake docx".utf8)
        _ = notes.folder("t", "Travel")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.summary.created, 1)
        XCTAssertEqual(m.summary.images, 1)
        XCTAssertEqual(m.summary.files, 1)
        XCTAssertEqual(m.summary.attachmentsLeft, 1)
        XCTAssertEqual(m.summary.photosOnly, 1, "the photo-only note is reported, not silently dropped")
        XCTAssertEqual(m.summary.failed, 0)
        let travel = try await collection("Travel")
        let favs = try await all()
        XCTAssertEqual(favs.count, 3)
        XCTAssertTrue(favs.allSatisfy { $0.collectionId == travel?.id })
        XCTAssertEqual(favs.filter { $0.kind == .image }.map(\.title), ["Trip"])
        XCTAssertEqual(favs.filter { $0.kind == .file }.count, 1)

        // Importing again changes nothing (the photo-only note is remembered too).
        let m2 = model()
        await ready(m2)
        await m2.startImport()
        XCTAssertEqual(m2.summary.unchanged, 2)
        let v20 = try await all().count
        XCTAssertEqual(v20, 3)
    }

    func testRecentlyDeletedFolderIsNotImportedUnlessTicked() async throws {
        // Case: folder Notes with "Keep" and folder 最近删除 (Recently Deleted) with "Gone"; import
        // without changing the ticks.
        // Expected: Notes ticked, 最近删除 not; 1 note chosen; only "Keep" is imported.
        notes.add("r", "Keep", "Keep\nyes")
        notes.add("d", "Gone", "Gone\nno")
        _ = notes.folder("r", "Notes"); _ = notes.folder("d", "最近删除")
        let m = model()
        await ready(m)
        XCTAssertEqual(m.rows.map(\.selected), [true, false])
        XCTAssertEqual(m.selectedNoteCount, 1)
        await m.startImport()
        let v21 = try await all().map(\.title)
        XCTAssertEqual(v21, ["Keep"])
    }

    func testFolderWithoutANameAndTwoAccountsWithTheSameFolderName() async throws {
        // Expected: an unnamed folder becomes "Notes"; "Notes" in iCloud and "Notes" On My Mac go
        // into one "Notes" collection; account names are shown.
        notes.add("x", "A", "A\n1")
        notes.add("y", "B", "B\n2")
        _ = notes.folder("x", "")
        _ = notes.folder("y", "Notes", account: "local", accountName: "On My Mac")
        let m = model()
        await ready(m)
        XCTAssertTrue(m.showsAccounts)
        await m.startImport()
        let colls = try await core.collections()
        XCTAssertEqual(colls.map(\.name), ["Notes"])
        XCTAssertEqual(m.summary.collectionsCreated, 1)
        let v22 = try await all().filter { $0.collectionId == colls[0].id }.count
        XCTAssertEqual(v22, 2)
    }

    func testTeamCollectionKeepsItsSharing() async throws {
        // Case: an existing Team collection "Family" matches the Notes folder.
        // Expected: imported favorites are Team (shared with teammates); a folder that becomes a new
        // collection stays Only me.
        let family = try await core.createCollection(name: "Family", parentId: nil)
        try await core.setCollectionTeam(id: family, team: true)
        notes.add("f", "Dentist", "Dentist\nTuesday 9:00")
        notes.add("p", "Diary", "Diary\nprivate")
        _ = notes.folder("f", "Family"); _ = notes.folder("p", "Private")
        let m = model()
        await ready(m)
        await m.startImport()
        let favs = try await all()
        let dentist = try XCTUnwrap(favs.first { $0.title == "Dentist" })
        let diary = try XCTUnwrap(favs.first { $0.title == "Diary" })
        let v23 = try await core.favorite(id: dentist.id).team
        XCTAssertTrue(v23)
        let v24 = try await core.favorite(id: diary.id).team
        XCTAssertFalse(v24)
        let v25 = try await collection("Private")?.team
        XCTAssertEqual(v25, false)
    }

    func testOneFolderFailingDoesNotStopTheOthers() async throws {
        // Case: folders A ("One") and B ("Two"); reading A fails with "Can't get folder.".
        // Expected: phase done; only "Two" is imported; the last error is "Can't get folder.".
        notes.add("a", "One", "One\nx"); notes.add("b", "Two", "Two\ny")
        _ = notes.folder("a", "A"); _ = notes.folder("b", "B")
        notes.pageErrors["a"] = NotesError.script(-1728, "Can't get folder.")
        let m = model()
        await ready(m)
        await m.startImport()
        XCTAssertEqual(m.phase, .done)
        let v26 = try await all().map(\.title)
        XCTAssertEqual(v26, ["Two"])
        XCTAssertEqual(m.lastError, "Can't get folder.")
    }

    func testPermissionAndNotesProblems() async throws {
        // Expected: each answer shows its own step.
        let m = model()
        notes.access = .denied
        await ready(m)
        XCTAssertEqual(m.phase, .denied)
        notes.access = .notesMissing
        await m.connect()
        XCTAssertEqual(m.phase, .notesMissing)
        notes.access = .failed("Nope")
        await m.connect()
        XCTAssertEqual(m.phase, .failed("Nope"))
        notes.access = .granted
        notes.foldersError = NotesError.notPermitted
        await m.connect()
        XCTAssertEqual(m.phase, .denied, "turned off after the prompt: same help")
        notes.foldersError = NotesError.script(-600, "Notes isn't running.")
        await m.connect()
        XCTAssertEqual(m.phase, .failed("Notes isn't running."))
        notes.foldersError = nil
        await m.connect()
        XCTAssertEqual(m.phase, .choose)
    }

    func testPermissionTurnedOffMidImportStops() async throws {
        // Case: folders A ("One") and B ("Two"); reading B fails because Notes access was turned off.
        // Expected: phase denied; "One" stays imported.
        notes.add("a", "One", "One\nx"); notes.add("b", "Two", "Two\ny")
        _ = notes.folder("a", "A"); _ = notes.folder("b", "B")
        let m = model()
        await ready(m)
        notes.pageErrors["b"] = NotesError.notPermitted
        await m.startImport()
        XCTAssertEqual(m.phase, .denied)
        let v27 = try await all().map(\.title)
        XCTAssertEqual(v27, ["One"], "what came in stays")
    }

    func testNeedsASubscription() async throws {
        // Expected: without a subscription the sheet never opens and nothing is imported.
        notes.add("a", "One", "One\nx")
        _ = notes.folder("a", "A")
        let m = model()
        m.requirePaid = { false }
        m.begin()
        XCTAssertFalse(m.isPresented)
        await m.connect()
        await m.startImport()
        let v28 = try await all().count
        XCTAssertEqual(v28, 0)
    }

    func testSelectAllAndNoneSkipEmptyFolders() async throws {
        // Case: folder A with one note and an empty folder; select none, press Import, then select all.
        // Expected: all selected at first; none gives 0 notes and not all selected; Import leaves the
        // phase at choose; select all ticks A but not the empty folder.
        notes.add("a", "One", "One\nx")
        _ = notes.folder("a", "A"); _ = notes.folder("e", "Empty")
        let m = model()
        await ready(m)
        XCTAssertTrue(m.allSelected)
        m.setAll(false)
        XCTAssertEqual(m.selectedNoteCount, 0)
        XCTAssertFalse(m.allSelected)
        await m.startImport()
        XCTAssertEqual(m.phase, .choose, "nothing chosen: Import does nothing")
        m.setAll(true)
        XCTAssertEqual(m.rows.map(\.selected), [true, false])
    }

    func testFinishingRefreshesTheLibrary() async throws {
        // Case: import one note with an onFinished handler set.
        // Expected: the handler runs once.
        notes.add("a", "One", "One\nx")
        _ = notes.folder("a", "A")
        let m = model()
        var refreshed = 0
        m.onFinished = { refreshed += 1 }
        await ready(m)
        await m.startImport()
        XCTAssertEqual(refreshed, 1)
    }
}
