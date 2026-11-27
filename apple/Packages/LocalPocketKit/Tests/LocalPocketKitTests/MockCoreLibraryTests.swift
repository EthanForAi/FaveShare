import XCTest
@testable import LocalPocketKit

/// MockCore as a library: listing, search, creating, importing, editing, Recently Deleted and
/// collections (incl. Team / Only me). The expected results are the real core's rules
/// (core/crates/lp-store), which MockCore has to mirror for app tests and demos.
///
/// Seeded sample library (Mac): 8 favorites f…1–f…8 in 4 collections:
/// 1 text "Company intro, short" (pinned, Sales kit) · 2 file "Price list 2026 Q4.pdf" (pinned, Sales kit)
/// 3 video "Product demo.mp4" (Sales kit) · 4 image "Winter promo banner.png" (Product images)
/// 5 text "Reply: shipping times" (Quick replies, conflict) · 6 text "课程介绍（家长版）" (Quick replies)
/// 7 link "Pricing page" (Sales kit) · 8 code "Deploy command" (Snippets)
final class MockCoreLibraryTests: XCTestCase {
    private var tmp: URL!

    override func setUpWithError() throws { tmp = try makeTempDir("lp-mock-lib") }
    override func tearDown() { try? FileManager.default.removeItem(at: tmp) }

    private func seeded() -> MockCore { MockCore(deviceName: "MacBook", kind: .mac) }
    private func empty() -> MockCore { MockCore(deviceName: "MacBook", kind: .mac, seed: false) }
    private func ids(_ core: MockCore, _ q: FavoriteQuery = FavoriteQuery()) async throws -> [String] { try await core.favorites(q).map(\.id) }
    private func note(_ core: MockCore, _ title: String, body: String = "body", in collection: String? = nil) async throws -> String {
        try await core.createText(title: title, body: body, kind: .text, collectionId: collection)
    }

    // MARK: Listing

    func testSeededListIsPinnedFirstThenNewest() async throws {
        // Case: list everything in the seeded library.
        // Expected: the two pinned items first (1 then 2, newer first), then by time: 3, 4, 6, 7, 5, 8.
        let list = try await ids(seeded())
        XCTAssertEqual(list, [1, 2, 3, 4, 6, 7, 5, 8].map(seedId))
    }

    func testKindFilterOnTheSeededLibrary() async throws {
        // Case: each type chip on the seeded library.
        // Expected: all → 8 items; text → the 3 texts and the code snippet; links → 7; images → 4; files → the PDF and the video.
        let core = seeded()
        let table: [(KindFilter, [Int])] = [(.all, [1, 2, 3, 4, 6, 7, 5, 8]), (.text, [1, 6, 5, 8]), (.links, [7]), (.images, [4]), (.files, [2, 3])]
        for (filter, expected) in table {
            let got = try await ids(core, FavoriteQuery(kind: filter))
            XCTAssertEqual(got, expected.map(seedId), "\(filter)")
        }
    }

    func testCollectionFilter() async throws {
        // Case: list one collection, an unknown collection, and a collection combined with a type chip.
        // Expected: Sales kit → 1, 2, 3, 7; unknown id → nothing; Sales kit + files → 2, 3.
        let core = seeded()
        let sales = try await ids(core, FavoriteQuery(collectionId: SeedCollection.sales))
        XCTAssertEqual(sales, [1, 2, 3, 7].map(seedId))
        let unknown = try await ids(core, FavoriteQuery(collectionId: "no-such-collection"))
        XCTAssertEqual(unknown, [])
        let salesFiles = try await ids(core, FavoriteQuery(collectionId: SeedCollection.sales, kind: .files))
        XCTAssertEqual(salesFiles, [2, 3].map(seedId))
    }

    func testUnsortedOnly() async throws {
        // Case: the seeded library has no unsorted favorites; then one is added without a collection.
        // Expected: unsortedOnly lists nothing, then exactly the new one; with a collection id set,
        // unsortedOnly is ignored (the collection wins).
        let core = seeded()
        let none = try await ids(core, FavoriteQuery(unsortedOnly: true))
        XCTAssertEqual(none, [])
        let id = try await note(core, "Loose note")
        let one = try await ids(core, FavoriteQuery(unsortedOnly: true))
        XCTAssertEqual(one, [id])
        let ignored = try await ids(core, FavoriteQuery(collectionId: SeedCollection.snippets, unsortedOnly: true))
        XCTAssertEqual(ignored, [seedId(8)])
    }

    func testPaging() async throws {
        // Case: offset and limit on the 8 seeded favorites (order 1, 2, 3, 4, 6, 7, 5, 8).
        // Expected: per row (offset, limit) → ids: the matching slice; nothing past the end; limit 0 → nothing.
        let core = seeded()
        let table: [(Int, Int, [Int])] = [
            (0, 200, [1, 2, 3, 4, 6, 7, 5, 8]), (0, 1, [1]), (2, 3, [3, 4, 6]), (7, 5, [8]), (8, 5, []), (100, 5, []), (0, 0, []),
            (0, 8, [1, 2, 3, 4, 6, 7, 5, 8]), (0, Int.max, [1, 2, 3, 4, 6, 7, 5, 8]),
        ]
        for (offset, limit, expected) in table {
            let got = try await ids(core, FavoriteQuery(offset: offset, limit: limit))
            XCTAssertEqual(got, expected.map(seedId), "offset \(offset) limit \(limit)")
        }
    }

    func testNegativeOffsetAndLimitAreClamped() async throws {
        // Case: a negative offset, and a negative limit (the real core's adapter clamps both at 0).
        // Expected: offset -3 behaves like 0 (first two items for limit 2); limit -1 returns nothing. No crash.
        let core = seeded()
        let fromStart = try await ids(core, FavoriteQuery(offset: -3, limit: 2))
        XCTAssertEqual(fromStart, [1, 2].map(seedId))
        let nothing = try await ids(core, FavoriteQuery(offset: 0, limit: -1))
        XCTAssertEqual(nothing, [])
    }

    // MARK: Search

    func testSearchMatchesTitleBodyTagsFilenameAndNotes() async throws {
        // Case: one-word searches that hit different fields of the seeded favorites.
        // Expected: per row (query → ids): 
        // "price" title of 2 · "tracking link" body of 5 · "ops" tag of 8 · "banner.png" file name of 4 ·
        // "northwind.example" body of 7 · "zzz" nothing; after adding a note to 8, "rollback" finds it.
        let core = seeded()
        let table: [(String, [Int])] = [("price", [2]), ("tracking link", [5]), ("ops", [8]), ("banner.png", [4]),
                                        ("northwind.example", [7]), ("zzz", [])]
        for (query, expected) in table {
            let got = try await ids(core, FavoriteQuery(text: query))
            XCTAssertEqual(got, expected.map(seedId), "\"\(query)\"")
        }
        try await core.update(id: seedId(8), title: nil, body: nil, notes: "Use the rollback script if it fails")
        let byNote = try await ids(core, FavoriteQuery(text: "rollback"))
        XCTAssertEqual(byNote, [seedId(8)])
    }

    func testSearchIgnoresCaseAndSurroundingWhitespace() async throws {
        // Case: the same search in upper case, mixed case, and padded with spaces / tabs.
        // Expected: always the price list (2).
        let core = seeded()
        for query in ["PRICE", "Price", "pRiCe", "  price  ", "\tprice\t", "price list 2026"] {
            let got = try await ids(core, FavoriteQuery(text: query))
            XCTAssertEqual(got, [seedId(2)], "\"\(query)\"")
        }
    }

    func testEmptyAndWhitespaceSearchListsEverything() async throws {
        // Case: an empty search and searches made only of spaces.
        // Expected: all 8 favorites, as with no search.
        let core = seeded()
        for query in ["", " ", "     "] {
            let got = try await ids(core, FavoriteQuery(text: query))
            XCTAssertEqual(got.count, 8, "\"\(query)\"")
        }
    }

    func testSearchCJKEmojiAndShortQueries() async throws {
        // Case: Chinese words of two characters, a single Chinese character, a full-width bracket,
        // one Latin letter pair, and an emoji in a new favorite.
        // Expected: "课程" and "家长" and "课" find favorite 6; "（" finds 6; "q4" finds the price list;
        // "🎉" finds only the new party note.
        let core = seeded()
        for query in ["课程", "家长", "课", "（"] {
            let got = try await ids(core, FavoriteQuery(text: query))
            XCTAssertEqual(got, [seedId(6)], query)
        }
        let q4 = try await ids(core, FavoriteQuery(text: "q4"))
        XCTAssertEqual(q4, [seedId(2)])
        let party = try await core.createText(title: nil, body: "Party on Friday 🎉 bring snacks", kind: .text, collectionId: nil)
        let emoji = try await ids(core, FavoriteQuery(text: "🎉"))
        XCTAssertEqual(emoji, [party])
    }

    func testSearchWithSeveralWordsNeedsAllOfThemInAnyOrder() async throws {
        // Case: two words that both occur in the price list but not next to each other / in another order,
        // and a pair where one word occurs nowhere.
        // Expected: every word must match somewhere in the favorite (the real core ANDs the terms):
        // "price q4" → 2; "2026 price" → 2; "price zzz" → nothing; "orders email" → 5.
        let core = seeded()
        let table: [(String, [Int])] = [("price q4", [2]), ("2026 price", [2]), ("price zzz", []), ("orders email", [5]),
                                        ("  price   q4  ", [2])]
        for (query, expected) in table {
            let got = try await ids(core, FavoriteQuery(text: query))
            XCTAssertEqual(got, expected.map(seedId), "\"\(query)\"")
        }
    }

    func testSearchCombinesWithKindAndCollectionAndSkipsDeleted() async throws {
        // Case: "pric" matches the price list (2, file) and the pricing page (7, link), both in Sales kit.
        // Expected: all → 2 then 7 (2 is pinned); links only → 7; in Quick replies → nothing;
        // after deleting 7 → only 2.
        let core = seeded()
        let both = try await ids(core, FavoriteQuery(text: "pric"))
        XCTAssertEqual(both, [seedId(2), seedId(7)])
        let links = try await ids(core, FavoriteQuery(text: "pric", kind: .links))
        XCTAssertEqual(links, [seedId(7)])
        let elsewhere = try await ids(core, FavoriteQuery(text: "pric", collectionId: SeedCollection.replies))
        XCTAssertEqual(elsewhere, [])
        try await core.delete(ids: [seedId(7)])
        let afterDelete = try await ids(core, FavoriteQuery(text: "pric"))
        XCTAssertEqual(afterDelete, [seedId(2)])
    }

    // MARK: Detail

    func testDetailOfASeededFile() async throws {
        // Case: open the seeded price list on an unlinked Mac.
        // Expected: file fields filled, no body, one delivery line for this device ("Saved here"),
        // and a local file URL named after the file that exists on disk.
        let core = seeded()
        let d = try await core.favorite(id: seedId(2))
        XCTAssertEqual(d.id, seedId(2))
        XCTAssertEqual(d.summary.kind, .file)
        XCTAssertEqual(d.summary.title, "Price list 2026 Q4.pdf")
        XCTAssertEqual(d.summary.subtitle, "PDF · 6 pages · 2.4 MB")
        XCTAssertEqual(d.summary.collectionId, SeedCollection.sales)
        XCTAssertTrue(d.summary.pinned)
        XCTAssertEqual(d.summary.localState, .local)
        XCTAssertEqual(d.summary.byteSize, 2_400_000)
        XCTAssertNil(d.body)
        XCTAssertEqual(d.notes, "")
        XCTAssertEqual(d.tags, ["pricing"])
        XCTAssertEqual(d.filename, "Price list 2026 Q4.pdf")
        XCTAssertEqual(d.info, "6 pages")
        XCTAssertFalse(d.keepOffline)
        XCTAssertEqual(d.originDeviceName, "MacBook")
        XCTAssertNil(d.conflict)
        XCTAssertFalse(d.team)
        XCTAssertEqual(d.deliveries, [DeviceDelivery(deviceId: core.deviceId, deviceName: "MacBook", deviceKind: .mac, isThisDevice: true,
                                                     status: "Saved here", ok: true, code: .savedHere)])
        let url = try XCTUnwrap(d.fileURL)
        XCTAssertEqual(url.lastPathComponent, "Price list 2026 Q4.pdf")
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
    }

    func testDetailOfTextHasBodyAndNoFile() async throws {
        // Case: open the seeded link favorite (7).
        // Expected: body is the URL, no file name, no file URL, local state "none".
        let d = try await seeded().favorite(id: seedId(7))
        XCTAssertEqual(d.summary.kind, .link)
        XCTAssertEqual(d.body, "https://northwind.example/pricing")
        XCTAssertNil(d.filename)
        XCTAssertNil(d.fileURL)
        XCTAssertEqual(d.summary.localState, AssetLocalState.none)
    }

    func testDetailOfSeededConflict() async throws {
        // Case: open the seeded favorite 5, which was edited on two devices.
        // Expected: delivery state "conflict" and a body conflict with the MacBook text (a) and the iPhone text (b).
        let d = try await seeded().favorite(id: seedId(5))
        XCTAssertEqual(d.summary.delivery, .conflict)
        let c = try XCTUnwrap(d.conflict)
        XCTAssertEqual(c.field, "body")
        XCTAssertEqual(c.a.deviceName, "MacBook")
        XCTAssertEqual(c.a.text, "Orders ship within 2 business days. You will get a tracking link by email.")
        XCTAssertEqual(c.b.deviceName, "iPhone")
        XCTAssertEqual(c.b.text, "Orders ship within 1–2 business days, and express delivery is available.")
        XCTAssertLessThan(c.a.editedAt, c.b.editedAt)
    }

    func testDetailOfUnknownIdIsNotFound() async {
        // Case: ask for ids that do not exist (random, empty).
        // Expected: CoreError.notFound.
        let core = seeded()
        await assertThrows(.notFound) { try await core.favorite(id: "no-such-id") }
        await assertThrows(.notFound) { try await core.favorite(id: "") }
    }

    // MARK: createText

    func testCreateTextForEachTextualKind() async throws {
        // Case: create a text, a link and a code favorite on an unlinked, empty core.
        // Expected: each exists with its kind, the given title, the body as one-line subtitle, no
        // collection, not pinned, "only here", no file; detail has the body, empty notes/tags and this
        // device as origin.
        let core = empty()
        let table: [(FavoriteKind, String, String)] = [(.text, "Note", "Line one\nLine two"), (.link, "Site", "https://example.com/a?b=1"),
                                                       (.code, "Snippet", "let x = 1\nprint(x)")]
        for (kind, title, body) in table {
            let id = try await core.createText(title: title, body: body, kind: kind, collectionId: nil)
            let d = try await core.favorite(id: id)
            XCTAssertEqual(d.summary.kind, kind, "\(kind)")
            XCTAssertEqual(d.summary.title, title, "\(kind)")
            XCTAssertEqual(d.summary.subtitle, body.replacingOccurrences(of: "\n", with: " "), "\(kind)")
            XCTAssertNil(d.summary.collectionId, "\(kind)")
            XCTAssertFalse(d.summary.pinned, "\(kind)")
            XCTAssertEqual(d.summary.delivery, .onlyHere, "\(kind)")
            XCTAssertEqual(d.summary.localState, AssetLocalState.none, "\(kind)")
            XCTAssertNil(d.summary.byteSize, "\(kind)")
            XCTAssertEqual(d.body, body, "\(kind)")
            XCTAssertEqual(d.notes, "", "\(kind)")
            XCTAssertEqual(d.tags, [], "\(kind)")
            XCTAssertNil(d.filename, "\(kind)")
            XCTAssertNil(d.fileURL, "\(kind)")
            XCTAssertEqual(d.originDeviceName, "MacBook", "\(kind)")
            XCTAssertFalse(d.keepOffline, "\(kind)")
        }
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 3)
    }

    func testCreateTextTrimsTheBody() async throws {
        // Case: a body wrapped in blank lines and spaces.
        // Expected: the stored body has no leading / trailing whitespace; inner line breaks stay.
        let core = empty()
        let id = try await core.createText(title: "T", body: "\n\n  first\n\nsecond  \n", kind: .text, collectionId: nil)
        let d = try await core.favorite(id: id)
        XCTAssertEqual(d.body, "first\n\nsecond")
        XCTAssertEqual(d.summary.subtitle, "first second")
    }

    func testCreateTextRejectsEmptyBodies() async throws {
        // Case: empty and whitespace-only bodies for text, code and link.
        // Expected: CoreError.invalid with "Write something first." (text, code) or "Add a link first." (link);
        // nothing is created.
        let core = empty()
        for body in ["", "   ", "\n\t \n"] {
            await assertThrows(.invalid("Write something first."), "text \"\(body)\"") {
                try await core.createText(title: "T", body: body, kind: .text, collectionId: nil)
            }
            await assertThrows(.invalid("Write something first."), "code \"\(body)\"") {
                try await core.createText(title: "T", body: body, kind: .code, collectionId: nil)
            }
            await assertThrows(.invalid("Add a link first."), "link \"\(body)\"") {
                try await core.createText(title: "T", body: body, kind: .link, collectionId: nil)
            }
        }
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 0)
    }

    func testCreateTextTitleHandling() async throws {
        // Case: title nil, "", spaces only, padded with spaces, and a normal title; body "Body line".
        // Expected: (the real core's rule) nil / empty / blank → the default title "Body line";
        // a padded title is stored trimmed; a normal title is stored as given.
        let core = empty()
        let table: [(String?, String)] = [(nil, "Body line"), ("", "Body line"), ("   ", "Body line"), ("\n", "Body line"),
                                          ("  Padded  ", "Padded"), ("My title", "My title"), ("标题 🎉", "标题 🎉")]
        for (title, expected) in table {
            let id = try await core.createText(title: title, body: "Body line", kind: .text, collectionId: nil)
            let stored = try await core.favorite(id: id).summary.title
            XCTAssertEqual(stored, expected, "title \(title.map { "\"\($0)\"" } ?? "nil")")
        }
    }

    func testDefaultTitleRule() {
        // Case: bodies around the 40-character limit (the rule shared with the Rust core, util.rs derive_title).
        // Expected: per row: first non-empty line with whitespace runs collapsed; up to 40 characters
        // unchanged; longer → cut at 40, moved back to the last space if the cut is inside a word and at
        // least 20 characters remain, trailing spaces and , ; : - – — . ， 、 ； ： removed, then "…".
        let a39 = String(repeating: "a", count: 39), a40 = String(repeating: "a", count: 40)
        let cjk39 = String(repeating: "课", count: 39), cjk40 = String(repeating: "课", count: 40)
        let b34 = String(repeating: "b", count: 34)
        let table: [(label: String, body: String, title: String)] = [
            ("short", "Hello", "Hello"),
            ("empty", "", ""),
            ("blank lines only", "\n \n\t\n", ""),
            ("first non-empty line", "\n\n   \n  Title here  \nsecond line", "Title here"),
            ("CRLF line ends", "one\r\ntwo", "one"),
            ("whitespace runs collapse", "a\t\tb   c", "a b c"),
            ("exactly 40", a40, a40),
            ("41 without spaces: hard cut", a40 + "a", a40 + "…"),
            ("41st character is a space: hard cut kept", a40 + " b", a40 + "…"),
            ("40th character is a space: cut before it", a39 + " bbb", a39 + "…"),
            ("only an early space (before 20): hard cut", "aaaaa " + String(repeating: "b", count: 40), "aaaaa " + b34 + "…"),
            ("cut at a word and drop the comma", "Remember to buy milk, eggs, bread, butter and cheese today", "Remember to buy milk, eggs, bread…"),
            ("next character is punctuation: hard cut kept", "Studio is open Saturday from 10am to 4pm, closed on Sunday.", "Studio is open Saturday from 10am to 4pm…"),
            ("CJK longer than 40: hard cut", cjk40 + "课课课课课", cjk40 + "…"),
            ("full-width comma at the cut is dropped", cjk39 + "，" + "课课课课课", cjk39 + "…"),
            ("emoji longer than 40", String(repeating: "😀", count: 41), String(repeating: "😀", count: 40) + "…"),
            ("trailing dash and dots at the cut are dropped", String(repeating: "a", count: 36) + " -.. tail", String(repeating: "a", count: 36) + "…"),
        ]
        for row in table {
            XCTAssertEqual(MockCore.defaultTitle(row.body), row.title, row.label)
        }
    }

    func testCreateTextInACollection() async throws {
        // Case: create in an existing collection, with an empty collection id, and with an unknown one.
        // Expected: existing → the favorite is in it and counted; "" → Unsorted (like nil in the real
        // core's bridge); unknown → CoreError.notFound and nothing is created.
        let core = seeded()
        let inSnippets = try await core.createText(title: "S", body: "x", kind: .code, collectionId: SeedCollection.snippets)
        let coll = try await core.favorite(id: inSnippets).summary.collectionId
        XCTAssertEqual(coll, SeedCollection.snippets)
        let snippetsCount = try await core.collections().first { $0.id == SeedCollection.snippets }?.count
        XCTAssertEqual(snippetsCount, 2)
        let unsorted = try await core.createText(title: "U", body: "x", kind: .text, collectionId: "")
        let unsortedColl = try await core.favorite(id: unsorted).summary.collectionId
        XCTAssertNil(unsortedColl)
        await assertThrows(.notFound) { try await core.createText(title: "Ghost", body: "x", kind: .text, collectionId: "no-such-collection") }
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 10, "8 seeded + the 2 that succeeded")
    }

    func testCreateTextKeepsLargeAndUnicodeBodies() async throws {
        // Case: a 1,000,000-character body, and a body with CJK, emoji and right-to-left text.
        // Expected: both are stored in full, unchanged.
        let core = empty()
        let big = String(repeating: "0123456789", count: 100_000)
        let bigId = try await core.createText(title: "Big", body: big, kind: .text, collectionId: nil)
        let storedBig = try await core.favorite(id: bigId).body
        XCTAssertEqual(storedBig?.count, 1_000_000)
        XCTAssertEqual(storedBig, big)
        let mixed = "课程 🎉👨‍👩‍👧 مرحبا שלום e\u{301}"
        let mixedId = try await core.createText(title: nil, body: mixed, kind: .text, collectionId: nil)
        let d = try await core.favorite(id: mixedId)
        XCTAssertEqual(d.body, mixed)
        XCTAssertEqual(d.summary.title, mixed, "short enough to be its own title")
    }

    func testNewFavoritesHaveUniqueLowercaseHexIds() async throws {
        // Case: create 50 favorites.
        // Expected: 50 different ids, each 32 lowercase hex characters.
        let core = empty()
        var seen = Set<String>()
        for i in 0..<50 { seen.insert(try await note(core, "n\(i)")) }
        XCTAssertEqual(seen.count, 50)
        for id in seen {
            XCTAssertEqual(id.count, 32, id)
            XCTAssertTrue(id.allSatisfy { "0123456789abcdef".contains($0) }, id)
        }
    }

    // MARK: importFile

    func testFileKindByExtension() {
        // Case: file extensions in lower and upper case, unknown and empty.
        // Expected: image for png/jpg/jpeg/heic/gif/webp/tiff, video for mp4/mov/m4v, file for the rest.
        let table: [(String, FavoriteKind)] = [
            ("png", .image), ("jpg", .image), ("jpeg", .image), ("heic", .image), ("gif", .image), ("webp", .image), ("tiff", .image),
            ("PNG", .image), ("HEIC", .image), ("JpG", .image),
            ("mp4", .video), ("mov", .video), ("m4v", .video), ("MOV", .video),
            ("pdf", .file), ("txt", .file), ("", .file), ("zip", .file), ("mp3", .file), ("docx", .file), ("png2", .file),
        ]
        for (ext, kind) in table { XCTAssertEqual(MockCore.kind(forExtension: ext), kind, "\"\(ext)\"") }
    }

    func testImportFileOfEachKind() async throws {
        // Case: import a 3-byte PDF, a 2,048-byte HEIC photo and a 5,000-byte movie.
        // Expected: file / image / video favorites titled with the file name, subtitle "<Kind> · <size>",
        // the byte size, local on this device, with a file name and a local file URL; no "already saved" hint.
        let core = empty()
        let table: [(String, Int, FavoriteKind, String)] = [("Quote.pdf", 3, .file, "File"), ("IMG_2041.HEIC", 2048, .image, "Image"),
                                                            ("Clip.mov", 5000, .video, "Video")]
        for (name, bytes, kind, word) in table {
            let url = try makeFile(in: tmp, named: name, bytes: bytes)
            let result = try await core.importFile(at: url, title: nil, collectionId: nil)
            XCTAssertNil(result.alreadyIn, name)
            let d = try await core.favorite(id: result.favoriteId)
            XCTAssertEqual(d.summary.kind, kind, name)
            XCTAssertEqual(d.summary.title, name, name)
            XCTAssertEqual(d.summary.subtitle, "\(word) · \(sizeText(Int64(bytes)))", name)
            XCTAssertEqual(d.summary.byteSize, Int64(bytes), name)
            XCTAssertEqual(d.summary.localState, .local, name)
            XCTAssertEqual(d.summary.delivery, .onlyHere, name)
            XCTAssertNil(d.summary.collectionId, name)
            XCTAssertEqual(d.filename, name, name)
            XCTAssertNil(d.body, name)
            XCTAssertEqual(d.fileURL?.lastPathComponent, name, name)
            let direct = try await core.fileURL(favoriteId: result.favoriteId)
            XCTAssertEqual(direct?.lastPathComponent, name, name)
        }
    }

    func testImportFileTitleHandling() async throws {
        // Case: import with a custom title, with an empty title and with a blank title.
        // Expected: the custom title is used; empty / blank fall back to the file name (real core's rule).
        let core = empty()
        let url = try makeFile(in: tmp, named: "Report.pdf", bytes: 10)
        let table: [(String?, String)] = [("Quarterly report", "Quarterly report"), (nil, "Report.pdf"), ("", "Report.pdf"), ("   ", "Report.pdf")]
        for (title, expected) in table {
            let r = try await core.importFile(at: url, title: title, collectionId: nil)
            let stored = try await core.favorite(id: r.favoriteId).summary.title
            XCTAssertEqual(stored, expected, "title \(title.map { "\"\($0)\"" } ?? "nil")")
        }
    }

    func testImportFileEdgeNames() async throws {
        // Case: an empty file, a name with CJK and emoji, and a name without an extension.
        // Expected: all import as given; the empty file has size 0; no extension → kind file.
        let core = empty()
        let emptyFile = try makeFile(in: tmp, named: "empty.png", bytes: 0)
        let e = try await core.importFile(at: emptyFile, title: nil, collectionId: nil)
        let emptySummary = try await core.favorite(id: e.favoriteId).summary
        XCTAssertEqual(emptySummary.byteSize, 0)
        XCTAssertEqual(emptySummary.kind, .image)
        let unicode = try makeFile(in: tmp, named: "报价单 🎉 final.pdf", bytes: 7)
        let u = try await core.importFile(at: unicode, title: nil, collectionId: nil)
        let unicodeDetail = try await core.favorite(id: u.favoriteId)
        XCTAssertEqual(unicodeDetail.summary.title, "报价单 🎉 final.pdf")
        XCTAssertEqual(unicodeDetail.filename, "报价单 🎉 final.pdf")
        let bare = try makeFile(in: tmp, named: "README", bytes: 7)
        let b = try await core.importFile(at: bare, title: nil, collectionId: nil)
        let bareKind = try await core.favorite(id: b.favoriteId).summary.kind
        XCTAssertEqual(bareKind, .file)
    }

    func testImportMissingFileCreatesNothing() async throws {
        // Case: import a path that does not exist (TC05: an invalid source creates no favorite).
        // Expected: CoreError.sourceMissing and the library stays empty.
        let core = empty()
        let missing = tmp.appendingPathComponent("gone.mov")
        await assertThrows(.sourceMissing) { try await core.importFile(at: missing, title: nil, collectionId: nil) }
        let count = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(count, 0)
    }

    func testImportIntoCollections() async throws {
        // Case: import into an existing collection and into an unknown one.
        // Expected: existing → stored there; unknown → CoreError.notFound and nothing is created.
        let core = seeded()
        let url = try makeFile(in: tmp, named: "Logo.png", bytes: 12)
        let r = try await core.importFile(at: url, title: nil, collectionId: SeedCollection.images)
        let coll = try await core.favorite(id: r.favoriteId).summary.collectionId
        XCTAssertEqual(coll, SeedCollection.images)
        await assertThrows(.notFound) { try await core.importFile(at: url, title: nil, collectionId: "no-such-collection") }
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 9)
    }

    func testImportSameFileAgainGivesAlreadySavedHint() async throws {
        // Case: (TC10) import the same file three times: first into Unsorted, then again, then after
        // moving the first copy into "Sales kit".
        // Expected: first → no hint; second → a new favorite with the hint "Unsorted"; third → hint "Sales kit".
        // A new favorite is created every time (4 → 8 seeded + 3).
        let core = seeded()
        let url = try makeFile(in: tmp, named: "Brochure.pdf", bytes: 64)
        let first = try await core.importFile(at: url, title: nil, collectionId: nil)
        XCTAssertNil(first.alreadyIn)
        let second = try await core.importFile(at: url, title: nil, collectionId: nil)
        XCTAssertEqual(second.alreadyIn, "Unsorted")
        XCTAssertNotEqual(second.favoriteId, first.favoriteId)
        try await core.move(ids: [first.favoriteId, second.favoriteId], toCollection: SeedCollection.sales)
        let third = try await core.importFile(at: url, title: nil, collectionId: nil)
        XCTAssertEqual(third.alreadyIn, "Sales kit")
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 11)
    }

    func testImportHintNeedsSameNameAndSizeAndALiveCopy() async throws {
        // Case: a file with the same name but another size; then the same file after the first copy
        // went to Recently Deleted.
        // Expected: no hint in both cases (the real core only points at a copy that is still in the library).
        let core = empty()
        let dirA = try makeTempDir("lp-mock-a"), dirB = try makeTempDir("lp-mock-b")
        defer { try? FileManager.default.removeItem(at: dirA); try? FileManager.default.removeItem(at: dirB) }
        let small = try makeFile(in: dirA, named: "Photo.jpg", bytes: 10)
        let large = try makeFile(in: dirB, named: "Photo.jpg", bytes: 20)
        let first = try await core.importFile(at: small, title: nil, collectionId: nil)
        let other = try await core.importFile(at: large, title: nil, collectionId: nil)
        XCTAssertNil(other.alreadyIn, "same name, different size")
        try await core.delete(ids: [first.favoriteId])
        let again = try await core.importFile(at: small, title: nil, collectionId: nil)
        XCTAssertNil(again.alreadyIn, "the only copy is in Recently Deleted")
    }

    // MARK: update / tags / pin / move

    func testUpdateChangesOnlyTheGivenFields() async throws {
        // Case: update title only, then body only, then notes only, then nothing.
        // Expected: each call changes just that field (the body also refreshes the one-line subtitle).
        let core = empty()
        let id = try await core.createText(title: "Old", body: "old body", kind: .text, collectionId: nil)
        try await core.update(id: id, title: "New", body: nil, notes: nil)
        var d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body ?? "", d.notes, d.summary.subtitle], ["New", "old body", "", "old body"])
        try await core.update(id: id, title: nil, body: "new\nbody", notes: nil)
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body ?? "", d.notes, d.summary.subtitle], ["New", "new\nbody", "", "new body"])
        try await core.update(id: id, title: nil, body: nil, notes: "remember")
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body ?? "", d.notes, d.summary.subtitle], ["New", "new\nbody", "remember", "new body"])
        try await core.update(id: id, title: nil, body: nil, notes: nil)
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body ?? "", d.notes, d.summary.subtitle], ["New", "new\nbody", "remember", "new body"])
        try await core.update(id: id, title: "", body: nil, notes: "")
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.notes], ["", ""], "an empty title and empty notes are stored as given, like the real core")
    }

    func testUpdateRejectsAnEmptyBody() async throws {
        // Case: update the body of a text and of a link favorite to "" and to whitespace.
        // Expected: CoreError.invalid ("Write something first." / "Add a link first."); the body is unchanged.
        let core = empty()
        let text = try await core.createText(title: "T", body: "keep me", kind: .text, collectionId: nil)
        let link = try await core.createText(title: "L", body: "https://example.com", kind: .link, collectionId: nil)
        for body in ["", "  \n "] {
            await assertThrows(.invalid("Write something first.")) { try await core.update(id: text, title: nil, body: body, notes: nil) }
            await assertThrows(.invalid("Add a link first.")) { try await core.update(id: link, title: nil, body: body, notes: nil) }
        }
        let textBody = try await core.favorite(id: text).body
        XCTAssertEqual(textBody, "keep me")
        let linkBody = try await core.favorite(id: link).body
        XCTAssertEqual(linkBody, "https://example.com")
    }

    func testEditingMovesAnItemToTheTopOfUnpinned() async throws {
        // Case: seeded order is 1, 2 (pinned), 3, 4, 6, 7, 5, 8; favorite 8 gets a new note.
        // Expected: its updatedAt becomes now, so the list is 1, 2, 8, 3, 4, 6, 7, 5.
        // (MockCore sorts by last change; the real core sorts by creation time, see the report.)
        let core = seeded()
        let before = try await core.favorite(id: seedId(8)).summary.updatedAt
        try await core.update(id: seedId(8), title: nil, body: nil, notes: "edited")
        let after = try await core.favorite(id: seedId(8)).summary.updatedAt
        XCTAssertGreaterThan(after, before)
        let list = try await ids(core)
        XCTAssertEqual(list, [1, 2, 8, 3, 4, 6, 7, 5].map(seedId))
    }

    func testSetTagsReplacesTheList() async throws {
        // Case: set tags, replace them, set duplicates and unicode, clear them.
        // Expected: the stored list is the last list given, in its order, with duplicates dropped
        // (the core's clean_tags rule: an exact duplicate is kept once), then empty.
        let core = seeded()
        try await core.setTags(id: seedId(1), tags: ["a", "b"])
        var tags = try await core.favorite(id: seedId(1)).tags
        XCTAssertEqual(tags, ["a", "b"])
        try await core.setTags(id: seedId(1), tags: ["价格", "🎉", "b", "b"])
        tags = try await core.favorite(id: seedId(1)).tags
        XCTAssertEqual(tags, ["价格", "🎉", "b"])
        try await core.setTags(id: seedId(1), tags: [])
        tags = try await core.favorite(id: seedId(1)).tags
        XCTAssertEqual(tags, [])
    }

    func testPinAndUnpin() async throws {
        // Case: pin favorite 8 (the oldest), pin it again, then unpin it and unpin 1.
        // Expected: pinned → it joins the pinned block, which is ordered by time (8 was just changed, so first);
        // pinning twice changes nothing more; unpinned → back among the others.
        let core = seeded()
        try await core.setPinned(id: seedId(8), pinned: true)
        var list = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(list.map(\.id), [8, 1, 2, 3, 4, 6, 7, 5].map(seedId))
        XCTAssertEqual(list.filter(\.pinned).map(\.id), [8, 1, 2].map(seedId))
        try await core.setPinned(id: seedId(8), pinned: true)
        list = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(list.filter(\.pinned).count, 3)
        try await core.setPinned(id: seedId(8), pinned: false)
        try await core.setPinned(id: seedId(1), pinned: false)
        list = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(list.filter(\.pinned).map(\.id), [seedId(2)])
        XCTAssertEqual(list.first?.id, seedId(2))
    }

    func testMoveBetweenCollectionsAndToUnsorted() async throws {
        // Case: move 5 and 6 from Quick replies to Snippets, then 5 to Unsorted (nil), then nothing ([]).
        // Expected: collection counts follow: Quick replies 2 → 0, Snippets 1 → 3 → 2; 5 ends in Unsorted.
        let core = seeded()
        try await core.move(ids: [seedId(5), seedId(6)], toCollection: SeedCollection.snippets)
        var counts = try await core.counts()
        XCTAssertEqual(counts.byCollection[SeedCollection.snippets], 3)
        XCTAssertNil(counts.byCollection[SeedCollection.replies], "no favorites left in Quick replies")
        try await core.move(ids: [seedId(5)], toCollection: nil)
        try await core.move(ids: [], toCollection: SeedCollection.sales)
        counts = try await core.counts()
        XCTAssertEqual(counts.byCollection[SeedCollection.snippets], 2)
        XCTAssertEqual(counts.byCollection[SeedCollection.sales], 4)
        XCTAssertEqual(counts.unsorted, 1)
        let coll5 = try await core.favorite(id: seedId(5)).summary.collectionId
        XCTAssertNil(coll5)
    }

    func testMoveToAnUnknownCollectionFails() async throws {
        // Case: move a favorite to a collection id that does not exist.
        // Expected: CoreError.notFound; the favorite stays where it was.
        let core = seeded()
        await assertThrows(.notFound) { try await core.move(ids: [seedId(1)], toCollection: "no-such-collection") }
        let coll = try await core.favorite(id: seedId(1)).summary.collectionId
        XCTAssertEqual(coll, SeedCollection.sales)
    }

    func testEditsOfUnknownFavoritesAreNotFound() async throws {
        // Case: update, tag, pin, move, delete, restore and purge with an id that does not exist;
        // and batch calls that mix a real id with an unknown one.
        // Expected: CoreError.notFound for each ("This item no longer exists."), and a failed batch
        // changes nothing (the real core applies a batch in one transaction).
        let core = seeded()
        let ghost = "no-such-favorite"
        await assertThrows(.notFound, "update") { try await core.update(id: ghost, title: "x", body: nil, notes: nil) }
        await assertThrows(.notFound, "setTags") { try await core.setTags(id: ghost, tags: ["x"]) }
        await assertThrows(.notFound, "setPinned") { try await core.setPinned(id: ghost, pinned: true) }
        await assertThrows(.notFound, "move") { try await core.move(ids: [ghost], toCollection: nil) }
        await assertThrows(.notFound, "delete") { try await core.delete(ids: [ghost]) }
        await assertThrows(.notFound, "restore") { try await core.restore(ids: [ghost]) }
        await assertThrows(.notFound, "purge") { try await core.purge(ids: [ghost]) }
        await assertThrows(.notFound, "setKeepOffline") { try await core.setKeepOffline(favoriteId: ghost, keep: true) }
        await assertThrows(.notFound, "move batch") { try await core.move(ids: [seedId(1), ghost], toCollection: nil) }
        await assertThrows(.notFound, "delete batch") { try await core.delete(ids: [seedId(1), ghost]) }
        let one = try await core.favorite(id: seedId(1)).summary
        XCTAssertEqual(one.collectionId, SeedCollection.sales, "the batch move did not move the real item")
        let trash = try await core.trash()
        XCTAssertEqual(trash, [], "the batch delete did not delete the real item")
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, 8)
    }

    // MARK: Recently Deleted

    func testDeleteMovesToRecentlyDeleted() async throws {
        // Case: (TC37) delete the seeded video.
        // Expected: it leaves the list and its collection count, appears in Recently Deleted with its
        // kind, title and 30 days left, and can still be opened by id.
        let core = seeded()
        try await core.delete(ids: [seedId(3)])
        let list = try await ids(core)
        XCTAssertEqual(list, [1, 2, 4, 6, 7, 5, 8].map(seedId))
        let trash = try await core.trash()
        XCTAssertEqual(trash.count, 1)
        XCTAssertEqual(trash.first?.id, seedId(3))
        XCTAssertEqual(trash.first?.kind, .video)
        XCTAssertEqual(trash.first?.title, "Product demo.mp4")
        XCTAssertEqual(trash.first?.daysLeft, 30)
        let counts = try await core.counts()
        XCTAssertEqual(counts.all, 7)
        XCTAssertEqual(counts.trash, 1)
        XCTAssertEqual(counts.byCollection[SeedCollection.sales], 3)
        let stillThere = try await core.favorite(id: seedId(3)).summary.title
        XCTAssertEqual(stillThere, "Product demo.mp4")
    }

    func testTrashIsNewestDeletionFirst() async throws {
        // Case: delete 8, then 1, then 4 and 6 together.
        // Expected: Recently Deleted lists the last deletion first: {4, 6} (same moment, either order), then 1, then 8.
        let core = seeded()
        try await core.delete(ids: [seedId(8)])
        try await core.delete(ids: [seedId(1)])
        try await core.delete(ids: [seedId(4), seedId(6)])
        let trash = try await core.trash().map(\.id)
        XCTAssertEqual(trash.count, 4)
        XCTAssertEqual(Set(trash.prefix(2)), [seedId(4), seedId(6)])
        XCTAssertEqual(Array(trash.suffix(2)), [seedId(1), seedId(8)])
    }

    func testDeletingTwiceKeepsTheFirstDeletionTime() async throws {
        // Case: delete a favorite, then delete it again.
        // Expected: the second delete is a no-op: one trash entry with the original deletion time.
        let core = seeded()
        try await core.delete(ids: [seedId(7)])
        let first = try await core.trash()
        try await core.delete(ids: [seedId(7)])
        let second = try await core.trash()
        XCTAssertEqual(second.count, 1)
        XCTAssertEqual(second.first?.deletedAt, first.first?.deletedAt)
    }

    func testRestoreBringsItBackUnchanged() async throws {
        // Case: (TC37) delete the pinned intro (1), then restore it; restore it once more.
        // Expected: it is back in its collection, still pinned, first in the list; Recently Deleted is
        // empty; restoring something that is not deleted changes nothing.
        let core = seeded()
        try await core.delete(ids: [seedId(1)])
        try await core.restore(ids: [seedId(1)])
        try await core.restore(ids: [seedId(1)])
        let list = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(list.map(\.id), [1, 2, 3, 4, 6, 7, 5, 8].map(seedId))
        XCTAssertTrue(list[0].pinned)
        XCTAssertEqual(list[0].collectionId, SeedCollection.sales)
        let trash = try await core.trash()
        XCTAssertEqual(trash, [])
    }

    func testEditingADeletedItemKeepsItDeleted() async throws {
        // Case: rename and pin a favorite while it is in Recently Deleted.
        // Expected: the edits are stored (the trash shows the new title) and the item stays deleted.
        let core = seeded()
        try await core.delete(ids: [seedId(8)])
        try await core.update(id: seedId(8), title: "Renamed in trash", body: nil, notes: nil)
        try await core.setPinned(id: seedId(8), pinned: true)
        let trash = try await core.trash()
        XCTAssertEqual(trash.map(\.title), ["Renamed in trash"])
        let list = try await ids(core)
        XCTAssertFalse(list.contains(seedId(8)))
    }

    func testPurgeRemovesADeletedItemForGood() async throws {
        // Case: (TC38) delete favorite 4, then purge it.
        // Expected: gone from Recently Deleted and from the library; opening it → notFound.
        let core = seeded()
        try await core.delete(ids: [seedId(4)])
        try await core.purge(ids: [seedId(4)])
        let trash = try await core.trash()
        XCTAssertEqual(trash, [])
        let counts = try await core.counts()
        XCTAssertEqual([counts.all, counts.trash], [7, 0])
        await assertThrows(.notFound) { try await core.favorite(id: seedId(4)) }
    }

    func testPurgeIgnoresItemsThatAreNotDeleted() async throws {
        // Case: purge a favorite that is still in the library (purge is only for Recently Deleted).
        // Expected: nothing happens: the favorite is still listed and can be opened.
        let core = seeded()
        try await core.purge(ids: [seedId(4)])
        let list = try await ids(core)
        XCTAssertEqual(list.count, 8)
        let title = try await core.favorite(id: seedId(4)).summary.title
        XCTAssertEqual(title, "Winter promo banner.png")
    }

    func testPurgeOnlyTheDeletedOnesOfABatch() async throws {
        // Case: 3 is deleted, 4 is not; purge both in one call.
        // Expected: 3 is gone for good, 4 is untouched.
        let core = seeded()
        try await core.delete(ids: [seedId(3)])
        try await core.purge(ids: [seedId(3), seedId(4)])
        await assertThrows(.notFound) { try await core.favorite(id: seedId(3)) }
        let list = try await ids(core)
        XCTAssertEqual(list, [1, 2, 4, 6, 7, 5, 8].map(seedId))
    }

    // MARK: Collections

    func testSeededCollections() async throws {
        // Case: list the seeded collections.
        // Expected: sorted by name with live counts: Product images 1, Quick replies 2, Sales kit 4,
        // Snippets 1; top level; colours 2, 1, 0, 3; all "Only me".
        let list = try await seeded().collections()
        XCTAssertEqual(list, [
            CollectionInfo(id: SeedCollection.images, name: "Product images", parentId: nil, colorIndex: 2, count: 1, team: false),
            CollectionInfo(id: SeedCollection.replies, name: "Quick replies", parentId: nil, colorIndex: 1, count: 2, team: false),
            CollectionInfo(id: SeedCollection.sales, name: "Sales kit", parentId: nil, colorIndex: 0, count: 4, team: false),
            CollectionInfo(id: SeedCollection.snippets, name: "Snippets", parentId: nil, colorIndex: 3, count: 1, team: false),
        ])
    }

    func testCreateCollections() async throws {
        // Case: create 7 collections on an empty core, one of them nested and one with a unicode name.
        // Expected: each is empty, "Only me", with colour index = number of collections before it mod 6
        // (0…5 then 0 again); the nested one has its parent's id; names are stored trimmed.
        let core = empty()
        var created: [String] = []
        for name in ["A", "B", "C", "D", "E", "F"] { created.append(try await core.createCollection(name: name, parentId: nil)) }
        let nested = try await core.createCollection(name: "  家庭 🏠  ", parentId: created[0])
        let list = try await core.collections()
        XCTAssertEqual(list.count, 7)
        for (i, id) in created.enumerated() {
            let c = try XCTUnwrap(list.first { $0.id == id })
            XCTAssertEqual(c.colorIndex, i, c.name)
            XCTAssertEqual(c.count, 0)
            XCTAssertNil(c.parentId)
            XCTAssertFalse(c.team)
        }
        let n = try XCTUnwrap(list.first { $0.id == nested })
        XCTAssertEqual(n.name, "家庭 🏠")
        XCTAssertEqual(n.parentId, created[0])
        XCTAssertEqual(n.colorIndex, 0)
        XCTAssertEqual(Set(list.map(\.id)).count, 7)
    }

    func testCollectionNamesMustNotBeBlank() async throws {
        // Case: create and rename with "", spaces and a line break.
        // Expected: CoreError.invalid("Give the collection a name."); nothing is created, the name is kept.
        let core = seeded()
        for name in ["", "   ", "\n"] {
            await assertThrows(.invalid("Give the collection a name."), "create \"\(name)\"") { try await core.createCollection(name: name, parentId: nil) }
            await assertThrows(.invalid("Give the collection a name."), "rename \"\(name)\"") { try await core.renameCollection(id: SeedCollection.sales, name: name) }
        }
        let list = try await core.collections()
        XCTAssertEqual(list.map(\.name), ["Product images", "Quick replies", "Sales kit", "Snippets"])
    }

    func testDuplicateCollectionNamesAreAllowed() async throws {
        // Case: create two collections with the same name.
        // Expected: both exist with different ids.
        let core = empty()
        let a = try await core.createCollection(name: "Recipes", parentId: nil)
        let b = try await core.createCollection(name: "Recipes", parentId: nil)
        XCTAssertNotEqual(a, b)
        let list = try await core.collections()
        XCTAssertEqual(list.map(\.name), ["Recipes", "Recipes"])
    }

    func testCollectionsAreSortedByNameIgnoringCase() async throws {
        // Case: collections named "banana", "Zebra", "Apple", "cherry", "apple pie".
        // Expected: Apple, apple pie, banana, cherry, Zebra (the real core orders with NOCASE; a
        // case-sensitive order would put "Zebra" before "apple pie").
        let core = empty()
        for name in ["banana", "Zebra", "Apple", "cherry", "apple pie"] { _ = try await core.createCollection(name: name, parentId: nil) }
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, ["Apple", "apple pie", "banana", "cherry", "Zebra"])
    }

    func testRenameCollection() async throws {
        // Case: rename "Snippets" to "  Code  ".
        // Expected: the name is "Code" (trimmed) and the list is re-sorted: Code, Product images, Quick replies, Sales kit.
        let core = seeded()
        try await core.renameCollection(id: SeedCollection.snippets, name: "  Code  ")
        let list = try await core.collections()
        XCTAssertEqual(list.map(\.name), ["Code", "Product images", "Quick replies", "Sales kit"])
        XCTAssertEqual(list.first?.id, SeedCollection.snippets)
    }

    func testCollectionCallsWithUnknownIdsAreNotFound() async throws {
        // Case: rename, share, delete an unknown collection; create a sub-collection under an unknown parent.
        // Expected: CoreError.notFound for each; the 4 seeded collections are unchanged.
        let core = seeded()
        let before = try await core.collections()
        await assertThrows(.notFound, "rename") { try await core.renameCollection(id: "nope", name: "X") }
        await assertThrows(.notFound, "team") { try await core.setCollectionTeam(id: "nope", team: true) }
        await assertThrows(.notFound, "delete") { try await core.deleteCollection(id: "nope", deleteContents: true) }
        await assertThrows(.notFound, "create under unknown parent") { try await core.createCollection(name: "Child", parentId: "nope") }
        let after = try await core.collections()
        XCTAssertEqual(after, before)
    }

    func testCollectionCountIgnoresDeletedItems() async throws {
        // Case: Sales kit has 4 favorites; one is deleted, then restored.
        // Expected: count 3, then 4 again.
        let core = seeded()
        try await core.delete(ids: [seedId(7)])
        var count = try await core.collections().first { $0.id == SeedCollection.sales }?.count
        XCTAssertEqual(count, 3)
        try await core.restore(ids: [seedId(7)])
        count = try await core.collections().first { $0.id == SeedCollection.sales }?.count
        XCTAssertEqual(count, 4)
    }

    func testDeleteCollectionKeepingItsFavorites() async throws {
        // Case: delete "Sales kit" (favorites 1, 2, 3, 7) with deleteContents false.
        // Expected: the collection is gone; its 4 favorites are in Unsorted; nothing is in Recently Deleted.
        let core = seeded()
        try await core.deleteCollection(id: SeedCollection.sales, deleteContents: false)
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, ["Product images", "Quick replies", "Snippets"])
        let unsorted = try await ids(core, FavoriteQuery(unsortedOnly: true))
        XCTAssertEqual(Set(unsorted), Set([1, 2, 3, 7].map(seedId)))
        let counts = try await core.counts()
        XCTAssertEqual([counts.all, counts.unsorted, counts.trash], [8, 4, 0])
    }

    func testDeleteCollectionWithItsFavorites() async throws {
        // Case: delete "Quick replies" (favorites 5, 6) with deleteContents true.
        // Expected: the collection is gone and both favorites are in Recently Deleted.
        let core = seeded()
        try await core.deleteCollection(id: SeedCollection.replies, deleteContents: true)
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, ["Product images", "Sales kit", "Snippets"])
        let trash = try await core.trash().map(\.id)
        XCTAssertEqual(Set(trash), Set([5, 6].map(seedId)))
        let counts = try await core.counts()
        XCTAssertEqual([counts.all, counts.trash], [6, 2])
    }

    func testDeleteCollectionAlsoRemovesSubCollections() async throws {
        // Case: Sales kit ▸ "2026" ▸ "Q4", with a note in each sub-collection; delete Sales kit keeping favorites.
        // Expected: all three collections are gone (no orphaned sub-collections) and the two notes plus
        // the 4 Sales kit favorites are in Unsorted.
        let core = seeded()
        let y2026 = try await core.createCollection(name: "2026", parentId: SeedCollection.sales)
        let q4 = try await core.createCollection(name: "Q4", parentId: y2026)
        let n1 = try await note(core, "In 2026", in: y2026)
        let n2 = try await note(core, "In Q4", in: q4)
        try await core.deleteCollection(id: SeedCollection.sales, deleteContents: false)
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, ["Product images", "Quick replies", "Snippets"])
        let unsorted = try await ids(core, FavoriteQuery(unsortedOnly: true))
        XCTAssertEqual(Set(unsorted), Set([seedId(1), seedId(2), seedId(3), seedId(7), n1, n2]))
    }

    func testDeleteCollectionWithContentsCoversSubCollections() async throws {
        // Case: Snippets ▸ "Shell" with one note; delete Snippets with deleteContents true.
        // Expected: both collections are gone; favorite 8 and the note are in Recently Deleted.
        let core = seeded()
        let shell = try await core.createCollection(name: "Shell", parentId: SeedCollection.snippets)
        let n = try await note(core, "ls -la", in: shell)
        try await core.deleteCollection(id: SeedCollection.snippets, deleteContents: true)
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, ["Product images", "Quick replies", "Sales kit"])
        let trash = try await core.trash().map(\.id)
        XCTAssertEqual(Set(trash), Set([seedId(8), n]))
    }

    func testDeleteCollectionLeavesAlreadyDeletedFavoritesAlone() async throws {
        // Case: favorite 5 was deleted earlier; then its collection "Quick replies" is deleted with its contents.
        // Expected: 5 keeps its original deletion time (it is not deleted a second time); 6 joins it in the trash.
        let core = seeded()
        try await core.delete(ids: [seedId(5)])
        let firstTime = try await core.trash().first?.deletedAt
        try await core.deleteCollection(id: SeedCollection.replies, deleteContents: true)
        let trash = try await core.trash()
        XCTAssertEqual(Set(trash.map(\.id)), Set([5, 6].map(seedId)))
        XCTAssertEqual(trash.first { $0.id == seedId(5) }?.deletedAt, firstTime)
    }

    func testRestoringIntoADeletedCollectionGoesToUnsorted() async throws {
        // Case: "Quick replies" is deleted with its favorites; favorite 6 is then restored.
        // Expected: 6 is back in the library in Unsorted (its collection no longer exists).
        let core = seeded()
        try await core.deleteCollection(id: SeedCollection.replies, deleteContents: true)
        try await core.restore(ids: [seedId(6)])
        let s = try await core.favorite(id: seedId(6)).summary
        XCTAssertNil(s.collectionId)
        let unsorted = try await ids(core, FavoriteQuery(unsortedOnly: true))
        XCTAssertEqual(unsorted, [seedId(6)])
    }

    // MARK: Team / Only me

    func testSharingACollectionWithTheTeam() async throws {
        // Case: share "Sales kit" with the team, then make it "Only me" again.
        // Expected: the collection's team flag and the `team` flag of its favorites follow; favorites in
        // other collections stay "Only me" throughout.
        let core = seeded()
        try await core.setCollectionTeam(id: SeedCollection.sales, team: true)
        var sales = try await core.collections().first { $0.id == SeedCollection.sales }
        XCTAssertEqual(sales?.team, true)
        var inSales = try await core.favorite(id: seedId(1)).team
        XCTAssertTrue(inSales, "a favorite in a Team collection is shared with the team")
        let elsewhere = try await core.favorite(id: seedId(8)).team
        XCTAssertFalse(elsewhere)
        let teamNames = try await core.collections().filter(\.team).map(\.name)
        XCTAssertEqual(teamNames, ["Sales kit"])
        try await core.setCollectionTeam(id: SeedCollection.sales, team: false)
        sales = try await core.collections().first { $0.id == SeedCollection.sales }
        XCTAssertEqual(sales?.team, false)
        inSales = try await core.favorite(id: seedId(1)).team
        XCTAssertFalse(inSales)
    }

    func testSharingCoversSubCollectionsAndNewOnes() async throws {
        // Case: Sales kit ▸ "2026" exists with a note; Sales kit is shared; then "Q4" is created under "2026".
        // Expected: "2026" and its note become Team; the new sub-collection "Q4" starts as Team;
        // making Sales kit "Only me" turns all three collections and the note back.
        let core = seeded()
        let y2026 = try await core.createCollection(name: "2026", parentId: SeedCollection.sales)
        let n = try await note(core, "Plan", in: y2026)
        try await core.setCollectionTeam(id: SeedCollection.sales, team: true)
        let q4 = try await core.createCollection(name: "Q4", parentId: y2026)
        var list = try await core.collections()
        XCTAssertEqual(Set(list.filter(\.team).map(\.id)), [SeedCollection.sales, y2026, q4])
        var noteTeam = try await core.favorite(id: n).team
        XCTAssertTrue(noteTeam)
        try await core.setCollectionTeam(id: SeedCollection.sales, team: false)
        list = try await core.collections()
        XCTAssertEqual(list.filter(\.team).map(\.id), [])
        noteTeam = try await core.favorite(id: n).team
        XCTAssertFalse(noteTeam)
    }

    func testMovingAFavoriteInAndOutOfATeamCollection() async throws {
        // Case: "Snippets" is a Team collection; favorite 6 is moved into it and later to Unsorted.
        // Expected: 6 is Team while it is in Snippets and "Only me" after it leaves.
        let core = seeded()
        try await core.setCollectionTeam(id: SeedCollection.snippets, team: true)
        var team = try await core.favorite(id: seedId(6)).team
        XCTAssertFalse(team)
        try await core.move(ids: [seedId(6)], toCollection: SeedCollection.snippets)
        team = try await core.favorite(id: seedId(6)).team
        XCTAssertTrue(team)
        try await core.move(ids: [seedId(6)], toCollection: nil)
        team = try await core.favorite(id: seedId(6)).team
        XCTAssertFalse(team)
    }

    // MARK: Counts

    func testCountsOfTheSeededLibrary() async throws {
        // Case: sidebar counts for the seeded Mac library, then after one delete.
        // Expected: all 8, unsorted 0, per collection 4 / 2 / 1 / 1, history 6, trash 0; after deleting
        // favorite 5: all 7, Quick replies 1, trash 1.
        let core = seeded()
        var counts = try await core.counts()
        XCTAssertEqual(counts, LibraryCounts(all: 8, unsorted: 0,
                                             byCollection: [SeedCollection.sales: 4, SeedCollection.replies: 2, SeedCollection.images: 1, SeedCollection.snippets: 1],
                                             history: 6, trash: 0))
        try await core.delete(ids: [seedId(5)])
        counts = try await core.counts()
        XCTAssertEqual(counts, LibraryCounts(all: 7, unsorted: 0,
                                             byCollection: [SeedCollection.sales: 4, SeedCollection.replies: 1, SeedCollection.images: 1, SeedCollection.snippets: 1],
                                             history: 6, trash: 1))
    }

    func testAnUnseededCoreIsEmpty() async throws {
        // Case: MockCore(seed: false).
        // Expected: no favorites, collections, history or trash.
        let core = empty()
        let counts = try await core.counts()
        XCTAssertEqual(counts, LibraryCounts(all: 0, unsorted: 0, byCollection: [:], history: 0, trash: 0))
        let collections = try await core.collections()
        XCTAssertEqual(collections, [])
        let duplicates = try await core.duplicateSuggestions()
        XCTAssertEqual(duplicates, [])
    }
}
