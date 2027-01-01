import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// One `RustCore`: favorites of every kind and state, collections, errors, start and shutdown.
final class LibraryTests: RustCoreTestCase {
    let missingId = String(repeating: "0", count: 32)

    private func expectError(_ expected: CoreError, _ label: String = "", file: StaticString = #filePath, line: UInt = #line,
                             _ body: () async throws -> Void) async {
        do {
            try await body()
            XCTFail("\(label): no error, expected \(expected)", file: file, line: line)
        } catch let e as CoreError {
            XCTAssertEqual(e, expected, label, file: file, line: line)
        } catch {
            XCTFail("\(label): \(error) is not a CoreError", file: file, line: line)
        }
    }

    private func file(_ name: String, bytes: Data) throws -> URL {
        let u = tempDir("src").appendingPathComponent(name)
        try bytes.write(to: u)
        return u
    }

    // MARK: Start

    func testMakeReportsTheGivenKindAndDataDirectory() throws {
        // Case: make for every DeviceKind.
        // Expected: deviceKind as given, dataDirectory as given, name as given, a 32-hex id.
        for kind in [DeviceKind.mac, .iphone, .ipad, .windows, .android, .other] {
            let core = try makeCore("Dev \(kind.rawValue)", kind: kind)
            XCTAssertEqual(core.deviceKind, kind)
            XCTAssertEqual(core.deviceName, "Dev \(kind.rawValue)")
            XCTAssertEqual(core.deviceId.count, 32)
            XCTAssertTrue(core.deviceId.allSatisfy { $0.isHexDigit && !$0.isUppercase }, core.deviceId)
            XCTAssertTrue(core.dataDirectory.lastPathComponent.hasPrefix("lp-rustcore-Dev"))
        }
    }

    func testMakeCreatesAMissingNestedDataFolder() throws {
        // Case: a data folder two levels below an existing temp folder.
        // Expected: created; the core starts.
        let dir = tempDir("nest").appendingPathComponent("a/b", isDirectory: true)
        let core = try RustCore.make(dataDirectory: dir, deviceName: "Mac", kind: .mac, secrets: InMemorySecretStore(),
                                     options: .init(networkAllowed: false, thumbnails: false, testMode: true))
        cores.append(core)
        var isDir: ObjCBool = false
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.path, isDirectory: &isDir))
        XCTAssertTrue(isDir.boolValue)
    }

    func testMakeFailsWhenTheDataFolderIsAFile() throws {
        // Case: the data "folder" path is an existing regular file.
        // Expected: CoreError.other starting "Can't create the data folder:".
        let f = tempDir("file").appendingPathComponent("not-a-folder")
        try Data("x".utf8).write(to: f)
        XCTAssertThrowsError(try RustCore.make(dataDirectory: f, deviceName: "Mac", kind: .mac, secrets: InMemorySecretStore(),
                                               options: .init(testMode: true))) { e in
            guard case .other(let m)? = e as? CoreError else { return XCTFail("\(e)") }
            XCTAssertTrue(m.hasPrefix("Can't create the data folder: "), m)
        }
    }

    func testDefaultDataDirectoryIsApplicationSupportLocalPocket() {
        // Case: defaultDataDirectory() (path only; nothing is created there).
        // Expected: ".../Application Support/LocalPocket".
        let d = RustCore.defaultDataDirectory()
        XCTAssertEqual(d.lastPathComponent, "LocalPocket")
        XCTAssertEqual(d.deletingLastPathComponent().lastPathComponent, "Application Support")
    }

    func testPhoneStartsWithTheNetworkOffAndMacWithItOn() async throws {
        // Case: an iPhone and a Mac made with networkAllowed left nil, both in a group.
        // Expected: the iPhone does not advertise and says "waitingForWiFi"; the Mac advertises.
        func make(_ kind: DeviceKind) throws -> RustCore {
            let c = try RustCore.make(dataDirectory: tempDir("net"), deviceName: kind.rawValue, kind: kind, secrets: InMemorySecretStore(),
                                      options: .init(thumbnails: false, testMode: true))
            cores.append(c)
            return c
        }
        let phone = try make(.iphone), mac = try make(.mac)
        try await phone.createGroup(password: "correct horse battery")
        try await mac.createGroup(password: "correct horse battery")
        let pi = await phone.discoveryInfo()
        XCTAssertNil(pi)
        let ps = await phone.syncStatus().phase
        XCTAssertEqual(ps, .waitingForWiFi)
        await eventually("Mac advertises") { await mac.discoveryInfo() != nil }
    }

    // MARK: Shutdown

    func testCallsAfterShutdownFailOrFallBack() async throws {
        // Case: shutdown, then a throwing call, syncStatus, settings and discoveryInfo.
        // Expected: favorites throws .other("The connection closed. Try again."); syncStatus is noGroup/0/0/0;
        // settings are the defaults; discoveryInfo is nil.
        let core = try makeCore("Mac")
        try await core.updateSettings(Settings(historyRetentionDays: 7))
        await core.shutdown()
        await expectError(.other("The connection closed. Try again."), "favorites") { _ = try await core.favorites(FavoriteQuery()) }
        await expectError(.other("The connection closed. Try again."), "createText") {
            _ = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        }
        await expectError(.other("The connection closed. Try again."), "newDeviceCode") { _ = try await core.newDeviceCode() }
        let s = await core.syncStatus()
        XCTAssertEqual(s, SyncStatus(phase: .noGroup, onlinePeers: 0, totalPeers: 0, pendingChanges: 0))
        let settings = await core.settings()
        XCTAssertEqual(settings, Settings())
        let info = await core.discoveryInfo()
        XCTAssertNil(info)
        await core.syncNow()
        await core.setNetworkAllowed(true)
        await core.peersChanged([])
    }

    func testShutdownFinishesEveryEventStream() async throws {
        // Case: two event streams open, then shutdown.
        // Expected: both streams end (the for-await loops return).
        let core = try makeCore("Mac")
        let s1 = core.events(), s2 = core.events()
        let t1 = Task { for await _ in s1 {}; return true }
        let t2 = Task { for await _ in s2 {}; return true }
        await core.shutdown()
        let e1 = await t1.value, e2 = await t2.value
        XCTAssertTrue(e1)
        XCTAssertTrue(e2)
    }

    // MARK: createText

    func testCreateTextForEachTextualKind() async throws {
        // Case: text, link and code with a title, in a collection.
        // Expected: kind kept, title kept, body kept, subtitle = one-line body, localState .none, delivery .onlyHere.
        let core = try makeCore("Mac")
        let c = try await core.createCollection(name: "Work", parentId: nil)
        for (kind, body) in [(FavoriteKind.text, "Hello\nthere"), (.link, "https://example.com/a?b=1"), (.code, "git pull\nnpm ci")] {
            let id = try await core.createText(title: "T-\(kind.rawValue)", body: body, kind: kind, collectionId: c)
            let d = try await core.favorite(id: id)
            XCTAssertEqual(d.summary.kind, kind)
            XCTAssertEqual(d.summary.title, "T-\(kind.rawValue)")
            XCTAssertEqual(d.body, body)
            XCTAssertEqual(d.summary.subtitle, Map.oneLine(body))
            XCTAssertEqual(d.summary.localState, AssetLocalState.none)
            XCTAssertEqual(d.summary.delivery, .onlyHere)
            XCTAssertEqual(d.summary.collectionId, c)
            XCTAssertNil(d.fileURL)
            XCTAssertNil(d.filename)
            XCTAssertFalse(d.team)
            XCTAssertNil(d.addedBy)
            let url = try await core.fileURL(favoriteId: id)
            XCTAssertNil(url)
        }
    }

    func testCreateTextRefusesFileKinds() async throws {
        // Case: createText with kind image, video and file.
        // Expected: .invalid("Only text, links and code can be typed in."), nothing created.
        let core = try makeCore("Mac")
        for kind in [FavoriteKind.image, .video, .file] {
            await expectError(.invalid("Only text, links and code can be typed in."), kind.rawValue) {
                _ = try await core.createText(title: nil, body: "x", kind: kind, collectionId: nil)
            }
        }
        let n = try await core.counts().all
        XCTAssertEqual(n, 0)
    }

    func testCreateTextRefusesBlankBodies() async throws {
        // Case: empty / whitespace / newline-only bodies for text, link and code.
        // Expected: link → "Add a link first.", text and code → "Write something first.".
        let core = try makeCore("Mac")
        for body in ["", "   ", "\n\t\n"] {
            await expectError(.invalid("Add a link first."), "link '\(body)'") { _ = try await core.createText(title: "x", body: body, kind: .link, collectionId: nil) }
            await expectError(.invalid("Write something first."), "text '\(body)'") { _ = try await core.createText(title: "x", body: body, kind: .text, collectionId: nil) }
            await expectError(.invalid("Write something first."), "code '\(body)'") { _ = try await core.createText(title: "x", body: body, kind: .code, collectionId: nil) }
        }
    }

    func testCreateTextIntoAMissingCollectionIsNotFound() async throws {
        // Case: collectionId of a collection that does not exist.
        // Expected: .notFound (like MockCore).
        let core = try makeCore("Mac")
        await expectError(.notFound) { _ = try await core.createText(title: nil, body: "x", kind: .text, collectionId: self.missingId) }
    }

    func testCreateTextWithBlankTitleGetsTheDefaultTitle() async throws {
        // Case: title nil, "", "   " with body "  First line \nsecond".
        // Expected: title "First line" each time (first non-empty line, like MockCore.defaultTitle).
        let core = try makeCore("Mac")
        for t in [nil, "", "   "] as [String?] {
            let id = try await core.createText(title: t, body: "  First line \nsecond", kind: .text, collectionId: nil)
            let title = try await core.favorite(id: id).summary.title
            XCTAssertEqual(title, "First line", "\(String(describing: t))")
        }
    }

    func testCreateTextUnicodeAndLongBodies() async throws {
        // Case: CJK + emoji + RTL body; a 100 000-character body.
        // Expected: bodies returned byte for byte; the long body's subtitle is its first 200 characters at most.
        let core = try makeCore("Mac")
        let uni = "课程介绍 🎉 مرحبا"
        let a = try await core.createText(title: nil, body: uni, kind: .text, collectionId: nil)
        let ua = try await core.favorite(id: a)
        XCTAssertEqual(ua.body, uni)
        XCTAssertEqual(ua.summary.title, uni)
        let long = String(repeating: "x", count: 100_000)
        let b = try await core.createText(title: "Long", body: long, kind: .text, collectionId: nil)
        let ub = try await core.favorite(id: b)
        XCTAssertEqual(ub.body?.count, 100_000)
        XCTAssertLessThanOrEqual(ub.summary.subtitle.count, 200)
        let found = try await core.favorites(FavoriteQuery(text: "课程"))
        XCTAssertEqual(found.map(\.id), [a])
    }

    // MARK: favorites(query)

    func testQueryFiltersByKind() async throws {
        // Case: one favorite of each kind (text, link, code, image, video, file); each KindFilter.
        // Expected: all=6; text=text+code; links=link; images=image; files=file+video (KindFilter.matches).
        let core = try makeCore("Mac")
        var ids: [FavoriteKind: String] = [:]
        ids[.text] = try await core.createText(title: nil, body: "t", kind: .text, collectionId: nil)
        ids[.link] = try await core.createText(title: nil, body: "https://l", kind: .link, collectionId: nil)
        ids[.code] = try await core.createText(title: nil, body: "c()", kind: .code, collectionId: nil)
        ids[.image] = try await core.importFile(at: try file("i.png", bytes: try XCTUnwrap(LocalTests.png(width: 4, height: 4))), title: nil, collectionId: nil).favoriteId
        ids[.video] = try await core.importFile(at: try file("v.mov", bytes: Data("mov".utf8)), title: nil, collectionId: nil).favoriteId
        ids[.file] = try await core.importFile(at: try file("f.pdf", bytes: Data("pdf".utf8)), title: nil, collectionId: nil).favoriteId
        for (kind, id) in ids {
            let k = try await core.favorite(id: id).summary.kind
            XCTAssertEqual(k, kind, "imported kind")
        }
        for filter in KindFilter.allCases {
            let got = Set(try await core.favorites(FavoriteQuery(kind: filter)).map(\.id))
            let expected = Set(ids.filter { filter.matches($0.key) }.map(\.value))
            XCTAssertEqual(got, expected, "\(filter)")
        }
    }

    func testQueryPagingAndClamping() async throws {
        // Case: 5 notes; offset/limit combinations incl. 0, negative and past the end.
        // Expected: the per-row count; limit 0 → none; negative offset → 0; negative limit → none.
        let core = try makeCore("Mac")
        for i in 0..<5 { _ = try await core.createText(title: "n\(i)", body: "b\(i)", kind: .text, collectionId: nil) }
        let rows: [(Int, Int, Int)] = [(0, 200, 5), (0, 2, 2), (2, 2, 2), (4, 2, 1), (5, 2, 0), (99, 2, 0), (0, 0, 0), (-3, 2, 2), (0, -1, 0), (0, Int.max, 5)]
        for (offset, limit, count) in rows {
            let got = try await core.favorites(FavoriteQuery(offset: offset, limit: limit))
            XCTAssertEqual(got.count, count, "offset \(offset) limit \(limit)")
        }
        let all = try await core.favorites(FavoriteQuery()).map(\.id)
        let p1 = try await core.favorites(FavoriteQuery(offset: 0, limit: 3)).map(\.id)
        let p2 = try await core.favorites(FavoriteQuery(offset: 3, limit: 3)).map(\.id)
        XCTAssertEqual(p1 + p2, all, "pages are consecutive")
    }

    func testQueryOrderIsPinnedFirstThenNewest() async throws {
        // Case: a, b, c created in order; a pinned.
        // Expected: [a, c, b].
        let core = try makeCore("Mac")
        let a = try await core.createText(title: "a", body: "a", kind: .text, collectionId: nil)
        let b = try await core.createText(title: "b", body: "b", kind: .text, collectionId: nil)
        let c = try await core.createText(title: "c", body: "c", kind: .text, collectionId: nil)
        try await core.setPinned(id: a, pinned: true)
        let order = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(order, [a, c, b])
        let pinned = try await core.favorites(FavoriteQuery()).first?.pinned
        XCTAssertEqual(pinned, true)
        try await core.setPinned(id: a, pinned: false)
        let order2 = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(order2, [c, b, a], "unpinned falls back to its time")
    }

    func testQueryTextSearchesEveryTermAcrossFields() async throws {
        // Case: notes with words in title, body, notes and tags; searches with one/two terms, case, no match.
        // Expected: the per-row result set (every whitespace-separated term must match, like MockCore).
        let core = try makeCore("Mac")
        let a = try await core.createText(title: "Shipping", body: "orders leave in two days", kind: .text, collectionId: nil)
        let b = try await core.createText(title: "Returns", body: "refund policy", kind: .text, collectionId: nil)
        try await core.update(id: b, title: nil, body: nil, notes: "ask the warehouse")
        try await core.setTags(id: a, tags: ["support"])
        let rows: [(String, Set<String>)] = [
            ("shipping", [a]), ("SHIPPING", [a]), ("orders", [a]), ("warehouse", [b]), ("support", [a]),
            ("orders days", [a]), ("orders refund", []), ("", [a, b]), ("   ", [a, b]), ("nothing-like-this", []),
        ]
        for (text, expected) in rows {
            let got = Set(try await core.favorites(FavoriteQuery(text: text)).map(\.id))
            XCTAssertEqual(got, expected, "'\(text)'")
        }
    }

    func testQueryByCollectionAndUnsorted() async throws {
        // Case: one note in "Work", one unsorted; queries by collection, unsortedOnly, both, a missing collection.
        // Expected: [inWork]; [loose]; collectionId wins over unsortedOnly; missing collection → [].
        let core = try makeCore("Mac")
        let work = try await core.createCollection(name: "Work", parentId: nil)
        let inWork = try await core.createText(title: nil, body: "w", kind: .text, collectionId: work)
        let loose = try await core.createText(title: nil, body: "l", kind: .text, collectionId: nil)
        let r1 = try await core.favorites(FavoriteQuery(collectionId: work)).map(\.id)
        XCTAssertEqual(r1, [inWork])
        let r2 = try await core.favorites(FavoriteQuery(unsortedOnly: true)).map(\.id)
        XCTAssertEqual(r2, [loose])
        let r3 = try await core.favorites(FavoriteQuery(collectionId: work, unsortedOnly: true)).map(\.id)
        XCTAssertEqual(r3, [inWork])
        let r4 = try await core.favorites(FavoriteQuery(collectionId: missingId)).map(\.id)
        XCTAssertEqual(r4, [])
    }

    func testQueryExcludesTrashedFavorites() async throws {
        // Case: two notes, one deleted.
        // Expected: only the live one is listed; the deleted one's detail still loads (in Recently Deleted).
        let core = try makeCore("Mac")
        let keep = try await core.createText(title: nil, body: "keep", kind: .text, collectionId: nil)
        let gone = try await core.createText(title: nil, body: "gone", kind: .text, collectionId: nil)
        try await core.delete(ids: [gone])
        let ids = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(ids, [keep])
        let body = try await core.favorite(id: gone).body
        XCTAssertEqual(body, "gone")
    }

    // MARK: update / tags / pin / move

    func testUpdateEachFieldAloneAndTogether() async throws {
        // Case: update title only, body only, notes only, all nil, all three.
        // Expected: only the given fields change; all-nil changes nothing.
        let core = try makeCore("Mac")
        let id = try await core.createText(title: "T", body: "B", kind: .text, collectionId: nil)
        try await core.update(id: id, title: "T2", body: nil, notes: nil)
        var d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body, d.notes], ["T2", "B", ""])
        try await core.update(id: id, title: nil, body: "B2\nline", notes: nil)
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body, d.notes, d.summary.subtitle], ["T2", "B2\nline", "", "B2 line"])
        try await core.update(id: id, title: nil, body: nil, notes: "N")
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body, d.notes], ["T2", "B2\nline", "N"])
        try await core.update(id: id, title: nil, body: nil, notes: nil)
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body, d.notes], ["T2", "B2\nline", "N"])
        try await core.update(id: id, title: "T3", body: "B3", notes: "")
        d = try await core.favorite(id: id)
        XCTAssertEqual([d.summary.title, d.body, d.notes], ["T3", "B3", ""])
    }

    func testUpdateWithBlankBodyIsRefused() async throws {
        // Case: update a note's and a link's body to "  ".
        // Expected: note → .invalid("Write something first."); link → .invalid("Add a link first.") (MockCore wording);
        // both bodies unchanged.
        let core = try makeCore("Mac")
        let note = try await core.createText(title: "T", body: "B", kind: .text, collectionId: nil)
        let link = try await core.createText(title: "L", body: "https://x", kind: .link, collectionId: nil)
        await expectError(.invalid("Write something first."), "note") { try await core.update(id: note, title: nil, body: "  ", notes: nil) }
        let nb = try await core.favorite(id: note).body
        XCTAssertEqual(nb, "B")
        await expectError(.invalid("Add a link first."), "link") { try await core.update(id: link, title: nil, body: " ", notes: nil) }
        let lb = try await core.favorite(id: link).body
        XCTAssertEqual(lb, "https://x")
    }

    func testUpdateOfAFileFavoriteKeepsItsFile() async throws {
        // Case: rename an imported PDF and add notes.
        // Expected: title and notes change; filename, size and bytes stay.
        let core = try makeCore("Mac")
        let r = try await core.importFile(at: try file("a.pdf", bytes: Data("pdf-bytes".utf8)), title: nil, collectionId: nil)
        try await core.update(id: r.favoriteId, title: "Renamed", body: nil, notes: "n")
        let d = try await core.favorite(id: r.favoriteId)
        XCTAssertEqual(d.summary.title, "Renamed")
        XCTAssertEqual(d.notes, "n")
        XCTAssertEqual(d.filename, "a.pdf")
        XCTAssertEqual(d.summary.byteSize, 9)
        XCTAssertEqual(try Data(contentsOf: try XCTUnwrap(d.fileURL)), Data("pdf-bytes".utf8))
    }

    func testSetTagsCleansLikeMockCore() async throws {
        // Case: tags with spaces, "#", duplicates and blanks; then an empty list.
        // Expected: trimmed, leading "#" dropped, blanks and duplicates removed; read back SORTED,
        // because the core stores tags as an add-wins set (lp-sync TagSet) so every device agrees.
        // (MockCore keeps the typed order: a known Mock/Rust difference, not a bug in the core.) Then [].
        let core = try makeCore("Mac")
        let id = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        let raw = ["  support ", "#urgent", "support", "", "  ", "##two", "中文"]
        try await core.setTags(id: id, tags: raw)
        let tags = try await core.favorite(id: id).tags
        XCTAssertEqual(tags, ["support", "two", "urgent", "中文"])
        try await core.setTags(id: id, tags: [])
        let none = try await core.favorite(id: id).tags
        XCTAssertEqual(none, [])
    }

    func testMoveBetweenCollectionsAndToUnsorted() async throws {
        // Case: two notes moved into A, one moved on to B, then both to Unsorted; counts after each step.
        // Expected: byCollection and unsorted counts per step.
        let core = try makeCore("Mac")
        let a = try await core.createCollection(name: "A", parentId: nil), b = try await core.createCollection(name: "B", parentId: nil)
        let n1 = try await core.createText(title: nil, body: "1", kind: .text, collectionId: nil)
        let n2 = try await core.createText(title: nil, body: "2", kind: .text, collectionId: nil)
        try await core.move(ids: [n1, n2], toCollection: a)
        var c = try await core.counts()
        XCTAssertEqual(c.byCollection[a], 2)
        XCTAssertEqual(c.unsorted, 0)
        try await core.move(ids: [n2], toCollection: b)
        c = try await core.counts()
        XCTAssertEqual(c.byCollection[a], 1)
        XCTAssertEqual(c.byCollection[b], 1)
        try await core.move(ids: [n1, n2], toCollection: nil)
        c = try await core.counts()
        XCTAssertEqual(c.unsorted, 2)
        XCTAssertEqual(c.byCollection[a] ?? 0, 0)
        try await core.move(ids: [], toCollection: a)
        let c2 = try await core.counts()
        XCTAssertEqual(c2, c, "moving nothing changes nothing")
    }

    func testMoveErrors() async throws {
        // Case: move into a missing collection; move a list containing a missing favorite.
        // Expected: .notFound both times and nothing moved (one unknown id fails the whole call).
        let core = try makeCore("Mac")
        let a = try await core.createCollection(name: "A", parentId: nil)
        let n = try await core.createText(title: nil, body: "1", kind: .text, collectionId: nil)
        await expectError(.notFound, "missing collection") { try await core.move(ids: [n], toCollection: self.missingId) }
        await expectError(.notFound, "missing favorite") { try await core.move(ids: [n, self.missingId], toCollection: a) }
        let coll = try await core.favorite(id: n).summary.collectionId
        XCTAssertNil(coll)
    }

    func testMutationsOfMissingIdsAreNotFound() async throws {
        // Case: every per-id mutation with an id that never existed, and with a malformed id.
        // Expected: .notFound each time.
        let core = try makeCore("Mac")
        for id in [missingId, "not-hex"] {
            await expectError(.notFound, "favorite \(id)") { _ = try await core.favorite(id: id) }
            await expectError(.notFound, "update \(id)") { try await core.update(id: id, title: "x", body: nil, notes: nil) }
            await expectError(.notFound, "setTags \(id)") { try await core.setTags(id: id, tags: ["a"]) }
            await expectError(.notFound, "setPinned \(id)") { try await core.setPinned(id: id, pinned: true) }
            await expectError(.notFound, "delete \(id)") { try await core.delete(ids: [id]) }
            await expectError(.notFound, "restore \(id)") { try await core.restore(ids: [id]) }
            await expectError(.notFound, "purge \(id)") { try await core.purge(ids: [id]) }
            await expectError(.notFound, "ensureLocal \(id)") { _ = try await core.ensureLocal(favoriteId: id) }
            await expectError(.notFound, "setKeepOffline \(id)") { try await core.setKeepOffline(favoriteId: id, keep: true) }
            await expectError(.notFound, "fileURL \(id)") { _ = try await core.fileURL(favoriteId: id) }
        }
    }

    // MARK: Trash

    func testDeleteRestorePurgeLifecycle() async throws {
        // Case: delete → trash; restore → live; delete → purge → gone everywhere.
        // Expected: trash ids/counts per step; after purge favorite(id:) is .notFound and not in trash.
        let core = try makeCore("Mac")
        let id = try await core.createText(title: "Gone", body: "x", kind: .text, collectionId: nil)
        try await core.delete(ids: [id])
        let t = try await core.trash()
        XCTAssertEqual(t.map(\.id), [id])
        XCTAssertEqual(t.first?.title, "Gone")
        XCTAssertEqual(t.first?.kind, .text)
        XCTAssertEqual(t.first?.daysLeft, 30)
        try await core.restore(ids: [id])
        let afterRestore = try await core.trash()
        XCTAssertEqual(afterRestore, [])
        let live = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(live, [id])
        try await core.delete(ids: [id])
        try await core.purge(ids: [id])
        await expectError(.notFound, "purged detail") { _ = try await core.favorite(id: id) }
        let c = try await core.counts()
        XCTAssertEqual(c.all, 0)
        XCTAssertEqual(c.trash, 0)
    }

    func testDeleteTwiceKeepsTheFirstDeletionTime() async throws {
        // Case: delete, read deletedAt, wait 20 ms, delete again.
        // Expected: the same deletedAt (like MockCore).
        let core = try makeCore("Mac")
        let id = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        try await core.delete(ids: [id])
        let first = try await core.trash().first?.deletedAt
        try await Task.sleep(for: .milliseconds(20))
        try await core.delete(ids: [id])
        let second = try await core.trash().first?.deletedAt
        XCTAssertEqual(first, second)
    }

    func testPurgeOfALiveFavoriteLeavesItAlone() async throws {
        // Case: purge a favorite that is not in Recently Deleted.
        // Expected: no error and it is still live (only trashed items can be purged, like MockCore).
        let core = try makeCore("Mac")
        let id = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        try await core.purge(ids: [id])
        let live = try await core.favorites(FavoriteQuery()).map(\.id)
        XCTAssertEqual(live, [id])
    }

    func testCallsNamingAPurgedFavorite() async throws {
        // Case: after purge, call every mutation again with the purged id.
        // Expected: favorite(id:) .notFound; delete/restore/purge no-ops (tombstone known, like MockCore);
        // update and setKeepOffline .notFound (MockCore: purgedIsNotFound).
        let core = try makeCore("Mac")
        let id = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        try await core.delete(ids: [id])
        try await core.purge(ids: [id])
        await expectError(.notFound, "detail") { _ = try await core.favorite(id: id) }
        try await core.delete(ids: [id])
        try await core.restore(ids: [id])
        try await core.purge(ids: [id])
        let c = try await core.counts()
        XCTAssertEqual(c.all, 0, "restore of a purged favorite brings nothing back")
        XCTAssertEqual(c.trash, 0)
        await expectError(.notFound, "update") { try await core.update(id: id, title: "x", body: nil, notes: nil) }
        let keepErr = await caught { try await core.setKeepOffline(favoriteId: id, keep: true) }
        // Fixed in lp-store `set_local_flag`: a purged favorite is not found here either.
        XCTAssertEqual(keepErr, .notFound, "keepOffline")
    }

    func testRestoreIntoADeletedCollectionLandsInUnsorted() async throws {
        // Case: a note in "Work" is deleted, then "Work" is deleted, then the note is restored.
        // Expected: the note is live with collectionId nil.
        let core = try makeCore("Mac")
        let work = try await core.createCollection(name: "Work", parentId: nil)
        let id = try await core.createText(title: nil, body: "x", kind: .text, collectionId: work)
        try await core.delete(ids: [id])
        try await core.deleteCollection(id: work, deleteContents: false)
        try await core.restore(ids: [id])
        let s = try await core.favorites(FavoriteQuery()).first
        XCTAssertEqual(s?.id, id)
        XCTAssertNil(s?.collectionId)
    }

    func testBatchDeleteRestoreAndEmptyLists() async throws {
        // Case: delete 3 at once, restore 2, purge 1 that is still trashed; empty lists for each.
        // Expected: trash counts 3 → 1 → 0; live 0 → 2 → 2; empty lists change nothing.
        let core = try makeCore("Mac")
        var ids: [String] = []
        for i in 0..<3 { ids.append(try await core.createText(title: nil, body: "\(i)", kind: .text, collectionId: nil)) }
        try await core.delete(ids: [])
        try await core.restore(ids: [])
        try await core.purge(ids: [])
        try await core.delete(ids: ids)
        var c = try await core.counts()
        XCTAssertEqual([c.all, c.trash], [0, 3])
        try await core.restore(ids: Array(ids.prefix(2)))
        c = try await core.counts()
        XCTAssertEqual([c.all, c.trash], [2, 1])
        try await core.purge(ids: [ids[2]])
        c = try await core.counts()
        XCTAssertEqual([c.all, c.trash], [2, 0])
    }

    func testTrashOrderIsNewestFirst() async throws {
        // Case: delete a, then b (20 ms apart).
        // Expected: trash ids [b, a].
        let core = try makeCore("Mac")
        let a = try await core.createText(title: nil, body: "a", kind: .text, collectionId: nil)
        let b = try await core.createText(title: nil, body: "b", kind: .text, collectionId: nil)
        try await core.delete(ids: [a])
        try await Task.sleep(for: .milliseconds(20))
        try await core.delete(ids: [b])
        let t = try await core.trash().map(\.id)
        XCTAssertEqual(t, [b, a])
    }

    func testResolveConflictOfAMissingFavoriteIsANoOp() async throws {
        // Case: resolveConflict on an id that never existed.
        // Expected: no error (characterization; MockCore also returns silently when there is no conflict).
        let core = try makeCore("Mac")
        do { try await core.resolveConflict(favoriteId: missingId, choice: .a) } catch { XCTFail("\(error)") }
        let n = try await core.counts().all
        XCTAssertEqual(n, 0)
    }

    func testResolveConflictWithoutAConflict() async throws {
        // Case: resolveConflict(.a / .b / .keepBoth) on a note that has no conflict.
        // Expected: no error and nothing changes (MockCore returns silently); body and count unchanged.
        let core = try makeCore("Mac")
        let id = try await core.createText(title: "T", body: "B", kind: .text, collectionId: nil)
        for choice in [ConflictChoice.a, .b, .keepBoth] {
            do { try await core.resolveConflict(favoriteId: id, choice: choice) } catch {
                XCTFail("\(choice): \(error)")
            }
        }
        let n = try await core.counts().all
        XCTAssertEqual(n, 1)
        let body = try await core.favorite(id: id).body
        XCTAssertEqual(body, "B")
    }

    // MARK: Collections

    func testCollectionCreateRenameNestAndSort() async throws {
        // Case: "beta", "Alpha", a child of Alpha; rename beta → "Gamma"; names with spaces trimmed.
        // Expected: names/parents as given (trimmed), sorted case-insensitively; colors are palette indexes.
        let core = try makeCore("Mac")
        let b = try await core.createCollection(name: "  beta ", parentId: nil)
        let a = try await core.createCollection(name: "Alpha", parentId: nil)
        let child = try await core.createCollection(name: "Child", parentId: a)
        let list = try await core.collections()
        XCTAssertEqual(Set(list.map(\.name)), ["beta", "Alpha", "Child"])
        XCTAssertEqual(list.first { $0.id == child }?.parentId, a)
        XCTAssertNil(list.first { $0.id == b }?.parentId)
        XCTAssertTrue(list.allSatisfy { $0.colorIndex >= 0 && $0.count == 0 && !$0.team })
        try await core.renameCollection(id: b, name: "Gamma")
        let names = try await core.collections().filter { $0.parentId == nil }.map(\.name)
        XCTAssertEqual(names, ["Alpha", "Gamma"])
    }

    func testCollectionNameErrors() async throws {
        // Case: create/rename with blank names; rename a missing collection; parent that does not exist.
        // Expected: .invalid("Give the collection a name.") for blank; .notFound for missing.
        let core = try makeCore("Mac")
        let a = try await core.createCollection(name: "A", parentId: nil)
        for blank in ["", "   ", "\n"] {
            await expectError(.invalid("Give the collection a name."), "create '\(blank)'") { _ = try await core.createCollection(name: blank, parentId: nil) }
            await expectError(.invalid("Give the collection a name."), "rename '\(blank)'") { try await core.renameCollection(id: a, name: blank) }
        }
        await expectError(.notFound, "rename missing") { try await core.renameCollection(id: self.missingId, name: "x") }
        await expectError(.notFound, "missing parent") { _ = try await core.createCollection(name: "x", parentId: self.missingId) }
        await expectError(.notFound, "team missing") { try await core.setCollectionTeam(id: self.missingId, team: true) }
        await expectError(.notFound, "delete missing") { try await core.deleteCollection(id: self.missingId, deleteContents: false) }
        let names = try await core.collections().map(\.name)
        XCTAssertEqual(names, ["A"])
    }

    func testDeleteCollectionMovesOrTrashesContentsAndSubcollections() async throws {
        // Case: A (1 note) with child B (1 note); delete A keeping contents. Then C (1 note) deleted with contents.
        // Expected: A and B gone, both notes unsorted; C gone, its note in Recently Deleted.
        let core = try makeCore("Mac")
        let a = try await core.createCollection(name: "A", parentId: nil)
        let b = try await core.createCollection(name: "B", parentId: a)
        let na = try await core.createText(title: nil, body: "a", kind: .text, collectionId: a)
        let nb = try await core.createText(title: nil, body: "b", kind: .text, collectionId: b)
        try await core.deleteCollection(id: a, deleteContents: false)
        let left = try await core.collections().map(\.id)
        XCTAssertEqual(left, [])
        let unsorted = Set(try await core.favorites(FavoriteQuery(unsortedOnly: true)).map(\.id))
        XCTAssertEqual(unsorted, [na, nb])
        let c = try await core.createCollection(name: "C", parentId: nil)
        let nc = try await core.createText(title: nil, body: "c", kind: .text, collectionId: c)
        try await core.deleteCollection(id: c, deleteContents: true)
        let trash = try await core.trash().map(\.id)
        XCTAssertEqual(trash, [nc])
        let counts = try await core.counts()
        XCTAssertEqual([counts.all, counts.trash], [2, 1])
    }

    func testDeleteCollectionTwiceIsANoOp() async throws {
        // Case: delete a collection, then delete it again.
        // Expected: the second call succeeds and changes nothing (like MockCore).
        let core = try makeCore("Mac")
        let a = try await core.createCollection(name: "A", parentId: nil)
        try await core.deleteCollection(id: a, deleteContents: false)
        do { try await core.deleteCollection(id: a, deleteContents: true) } catch { XCTFail("second delete: \(error)") }
        let n = try await core.collections().count
        XCTAssertEqual(n, 0)
    }

    func testSetCollectionTeamCoversSubcollections() async throws {
        // Case: parent P with child C; setCollectionTeam(P, true), then false; a new child of a team collection.
        // Expected: P and C team=true; then both false; a child made inside a team collection is team too (MockCore rule).
        let core = try makeCore("Mac")
        try await core.createGroup(password: "correct horse battery")
        let p = try await core.createCollection(name: "P", parentId: nil)
        let c = try await core.createCollection(name: "C", parentId: p)
        try await core.setCollectionTeam(id: p, team: true)
        var list = try await core.collections()
        XCTAssertEqual(list.first { $0.id == p }?.team, true)
        XCTAssertEqual(list.first { $0.id == c }?.team, true)
        let note = try await core.createText(title: nil, body: "x", kind: .text, collectionId: c)
        let team = try await core.favorite(id: note).team
        XCTAssertTrue(team, "a favorite in a Team collection is shared")
        let late = try await core.createCollection(name: "Late", parentId: p)
        let lateTeam = try await core.collections().first { $0.id == late }?.team
        XCTAssertEqual(lateTeam, true)
        try await core.setCollectionTeam(id: p, team: false)
        list = try await core.collections()
        XCTAssertEqual(list.filter(\.team).map(\.name), [])
        let notTeam = try await core.favorite(id: note).team
        XCTAssertFalse(notTeam)
    }

    // MARK: Files

    func testImportEachFileKindByExtension() async throws {
        // Case: files named .png/.jpg (image), .mov/.mp4 (video), .pdf/.zip/no extension (file).
        // Expected: the per-row kind; localState .local; byteSize = file size; title = file name; delivery .onlyHere.
        let core = try makeCore("Mac")
        let rows: [(String, FavoriteKind)] = [("a.png", .image), ("b.jpg", .image), ("c.mov", .video), ("d.mp4", .video),
                                              ("e.pdf", .file), ("f.zip", .file), ("Makefile", .file)]
        for (i, (name, kind)) in rows.enumerated() {
            let bytes = Data((0..<(100 + i)).map { UInt8(truncatingIfNeeded: $0 &+ i) })
            let r = try await core.importFile(at: try file(name, bytes: bytes), title: nil, collectionId: nil)
            XCTAssertNil(r.alreadyIn, name)
            let d = try await core.favorite(id: r.favoriteId)
            XCTAssertEqual(d.summary.kind, kind, name)
            XCTAssertEqual(d.summary.localState, .local, name)
            XCTAssertEqual(d.summary.byteSize, Int64(100 + i), name)
            XCTAssertEqual(d.summary.title, name, name)
            XCTAssertEqual(d.filename, name, name)
            XCTAssertEqual(d.summary.delivery, .onlyHere, name)
            XCTAssertEqual(d.fileURL?.lastPathComponent, name, name)
            XCTAssertNil(d.body, name)
        }
    }

    func testImportWithTitleAndCollection() async throws {
        // Case: import with title "Quarterly" into "Work"; a blank title.
        // Expected: title "Quarterly", collectionId Work; blank title → the file name.
        let core = try makeCore("Mac")
        let work = try await core.createCollection(name: "Work", parentId: nil)
        let r = try await core.importFile(at: try file("q.pdf", bytes: Data("q".utf8)), title: "Quarterly", collectionId: work)
        let s = try await core.favorite(id: r.favoriteId).summary
        XCTAssertEqual(s.title, "Quarterly")
        XCTAssertEqual(s.collectionId, work)
        let r2 = try await core.importFile(at: try file("r.pdf", bytes: Data("r".utf8)), title: "   ", collectionId: nil)
        let t2 = try await core.favorite(id: r2.favoriteId).summary.title
        XCTAssertEqual(t2, "r.pdf")
        await expectError(.notFound, "missing collection") {
            _ = try await core.importFile(at: try self.file("s.pdf", bytes: Data("s".utf8)), title: nil, collectionId: self.missingId)
        }
    }

    func testImportZeroByteFile() async throws {
        // Case: an empty file "empty.txt".
        // Expected: saved as a file of 0 bytes, local, fileURL readable and empty.
        let core = try makeCore("Mac")
        let r = try await core.importFile(at: try file("empty.txt", bytes: Data()), title: nil, collectionId: nil)
        let d = try await core.favorite(id: r.favoriteId)
        XCTAssertEqual(d.summary.byteSize, 0)
        XCTAssertEqual(d.summary.localState, .local)
        XCTAssertEqual(d.summary.subtitle, "TXT · \(Map.bytes(0))")
        let url = try unwrap(try await core.fileURL(favoriteId: r.favoriteId))
        XCTAssertEqual(try Data(contentsOf: url), Data())
    }

    func testImportLargeFileKeepsEveryByte() async throws {
        // Case: a 12 MiB + 7 bytes file with a non-repeating pattern.
        // Expected: byteSize exact, stored bytes identical.
        let core = try makeCore("Mac")
        var bytes = Data(count: 12 * 1_048_576 + 7)
        bytes.withUnsafeMutableBytes { p in for i in stride(from: 0, to: p.count, by: 997) { p[i] = UInt8(truncatingIfNeeded: i / 997) } }
        let r = try await core.importFile(at: try file("big.bin", bytes: bytes), title: nil, collectionId: nil)
        let d = try await core.favorite(id: r.favoriteId)
        XCTAssertEqual(d.summary.byteSize, Int64(bytes.count))
        XCTAssertEqual(try Data(contentsOf: try XCTUnwrap(d.fileURL)), bytes)
    }

    func testImportMissingFileOrAFolder() async throws {
        // Case: a path that does not exist; a directory.
        // Expected: .sourceMissing for the missing path; a folder is refused with a CoreError; nothing saved.
        let core = try makeCore("Mac")
        await expectError(.sourceMissing, "missing") {
            _ = try await core.importFile(at: self.tempDir("x").appendingPathComponent("nope.pdf"), title: nil, collectionId: nil)
        }
        do {
            _ = try await core.importFile(at: tempDir("folder"), title: nil, collectionId: nil)
            XCTFail("a folder was imported")
        } catch { XCTAssertTrue(error is CoreError, "\(error)") }
        let n = try await core.counts().all
        XCTAssertEqual(n, 0)
    }

    func testDuplicateHintNamesTheCollectionOfTheLiveCopy() async throws {
        // Case: same bytes imported into "Work", then again unsorted; then the first copy deleted and a third import.
        // Expected: second import alreadyIn "Work"; after the Work copy is trashed, the hint names "Unsorted" (the live copy).
        let core = try makeCore("Mac")
        let work = try await core.createCollection(name: "Work", parentId: nil)
        let bytes = Data("same bytes".utf8)
        let r1 = try await core.importFile(at: try file("a.pdf", bytes: bytes), title: nil, collectionId: work)
        let r2 = try await core.importFile(at: try file("b.pdf", bytes: bytes), title: nil, collectionId: nil)
        XCTAssertEqual(r2.alreadyIn, "Work")
        try await core.delete(ids: [r1.favoriteId])
        let r3 = try await core.importFile(at: try file("c.pdf", bytes: bytes), title: nil, collectionId: nil)
        XCTAssertEqual(r3.alreadyIn, "Unsorted")
        let dups = try await core.duplicateSuggestions()
        XCTAssertEqual(dups.count, 1)
        XCTAssertEqual(Set(dups.first?.favoriteIds ?? []), [r2.favoriteId, r3.favoriteId], "trashed copies are not suggested")
    }

    func testDuplicateSuggestionsEmptyWithoutDuplicates() async throws {
        // Case: two different notes and two different files.
        // Expected: no suggestions ([]), like MockCore.
        let core = try makeCore("Mac")
        _ = try await core.createText(title: nil, body: "one", kind: .text, collectionId: nil)
        _ = try await core.createText(title: nil, body: "two", kind: .text, collectionId: nil)
        _ = try await core.importFile(at: try file("a.bin", bytes: Data([1])), title: nil, collectionId: nil)
        _ = try await core.importFile(at: try file("b.bin", bytes: Data([2])), title: nil, collectionId: nil)
        let d = try await core.duplicateSuggestions()
        XCTAssertEqual(d, [])
    }

    func testEnsureLocalAndKeepOfflineOnThisDevice() async throws {
        // Case: ensureLocal of a note and a local file; keepOffline on/off for the file and a note.
        // Expected: .none and .local; keepOffline true then false.
        let core = try makeCore("Mac")
        let note = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        let r = try await core.importFile(at: try file("a.pdf", bytes: Data("a".utf8)), title: nil, collectionId: nil)
        let s1 = try await core.ensureLocal(favoriteId: note)
        XCTAssertEqual(s1, AssetLocalState.none)
        let s2 = try await core.ensureLocal(favoriteId: r.favoriteId)
        XCTAssertEqual(s2, .local)
        try await core.setKeepOffline(favoriteId: r.favoriteId, keep: true)
        let k1 = try await core.favorite(id: r.favoriteId).keepOffline
        XCTAssertTrue(k1)
        try await core.setKeepOffline(favoriteId: r.favoriteId, keep: false)
        let k2 = try await core.favorite(id: r.favoriteId).keepOffline
        XCTAssertFalse(k2)
        try await core.setKeepOffline(favoriteId: note, keep: true)
        let k3 = try await core.favorite(id: note).keepOffline
        XCTAssertTrue(k3)
    }

    func testFileURLOfATrashedFile() async throws {
        // Case: an imported file moved to Recently Deleted.
        // Expected: fileURL is still the named file with the same bytes (restorable until purged).
        let core = try makeCore("Mac")
        let r = try await core.importFile(at: try file("a.pdf", bytes: Data("abc".utf8)), title: nil, collectionId: nil)
        try await core.delete(ids: [r.favoriteId])
        let url = try await core.fileURL(favoriteId: r.favoriteId)
        XCTAssertEqual(url?.lastPathComponent, "a.pdf")
        XCTAssertEqual(url.flatMap { try? Data(contentsOf: $0) }, Data("abc".utf8))
    }

    func testFileURLKeepsTheExtensionOfAVeryLongName() async throws {
        // Case: import "<230 × c>.pdf" (valid on APFS).
        // Expected: the named link ends in ".pdf", is 200 characters, and holds the bytes.
        let core = try makeCore("Mac")
        let name = String(repeating: "c", count: 230) + ".pdf"
        let r = try await core.importFile(at: try file(name, bytes: Data("pdf".utf8)), title: nil, collectionId: nil)
        let url = try unwrap(try await core.fileURL(favoriteId: r.favoriteId))
        XCTAssertEqual(url.pathExtension, "pdf")
        XCTAssertEqual(url.lastPathComponent.count, 200)
        XCTAssertEqual(try Data(contentsOf: url), Data("pdf".utf8))
    }

    func testFileURLOfTwoFavoritesSharingBytesHaveTheirOwnNames() async throws {
        // Case: the same bytes imported as "a.pdf" and "b.pdf".
        // Expected: two different URLs named a.pdf and b.pdf, same bytes.
        let core = try makeCore("Mac")
        let bytes = Data("shared".utf8)
        let a = try await core.importFile(at: try file("a.pdf", bytes: bytes), title: nil, collectionId: nil)
        let b = try await core.importFile(at: try file("b.pdf", bytes: bytes), title: nil, collectionId: nil)
        let ua = try unwrap(try await core.fileURL(favoriteId: a.favoriteId))
        let ub = try unwrap(try await core.fileURL(favoriteId: b.favoriteId))
        XCTAssertEqual([ua.lastPathComponent, ub.lastPathComponent], ["a.pdf", "b.pdf"])
        XCTAssertEqual(try Data(contentsOf: ua), bytes)
        XCTAssertEqual(try Data(contentsOf: ub), bytes)
    }

    func testNamedLinksAreClearedAtStartAndKeptByMaintenance() async throws {
        // Case: get a file URL, run maintenance, then restart the core on the same folder.
        // Expected: the link survives maintenance (younger than 1 h); after restart it is gone until asked for again.
        let dir = tempDir("named"), secrets = InMemorySecretStore()
        func start() throws -> RustCore {
            let c = try RustCore.make(dataDirectory: dir, deviceName: "Mac", kind: .mac, secrets: secrets, options: .init(networkAllowed: false, thumbnails: false, testMode: true))
            cores.append(c)
            return c
        }
        let a = try start()
        let r = try await a.importFile(at: try file("a.pdf", bytes: Data("abc".utf8)), title: nil, collectionId: nil)
        let url = try unwrap(try await a.fileURL(favoriteId: r.favoriteId))
        try await a.runMaintenance()
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
        await a.shutdown()
        cores.removeAll { $0 === a }
        let b = try start()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        let again = try unwrap(try await b.fileURL(favoriteId: r.favoriteId))
        XCTAssertEqual(again, url)
        XCTAssertEqual(try Data(contentsOf: again), Data("abc".utf8))
    }

    func testStorageReportCountsFavoritesAndTrash() async throws {
        // Case: import 100 000 bytes, then delete it.
        // Expected: favoritesBytes ≥ 100 000 before; trashBytes ≥ 100 000 after; cache limit = 500 MiB (default).
        let core = try makeCore("Mac")
        let r = try await core.importFile(at: try file("a.bin", bytes: Data(count: 100_000)), title: nil, collectionId: nil)
        let before = try await core.storageReport()
        XCTAssertGreaterThanOrEqual(before.favoritesBytes, 100_000)
        XCTAssertEqual(before.historyCacheLimitBytes, 500 * 1_048_576)
        XCTAssertEqual(before.partialBytes, 0)
        try await core.delete(ids: [r.favoriteId])
        let after = try await core.storageReport()
        XCTAssertGreaterThanOrEqual(after.trashBytes, 100_000)
    }

    // MARK: Counts and events

    func testCountsByCollectionHistoryAndTrash() async throws {
        // Case: 2 notes in A, 1 in B, 1 unsorted, 1 trashed, 2 clips.
        // Expected: all 4, unsorted 1, byCollection [A: 2, B: 1], history 2, trash 1.
        let core = try makeCore("Mac")
        let a = try await core.createCollection(name: "A", parentId: nil), b = try await core.createCollection(name: "B", parentId: nil)
        _ = try await core.createText(title: nil, body: "1", kind: .text, collectionId: a)
        _ = try await core.createText(title: nil, body: "2", kind: .text, collectionId: a)
        _ = try await core.createText(title: nil, body: "3", kind: .text, collectionId: b)
        _ = try await core.createText(title: nil, body: "4", kind: .text, collectionId: nil)
        let t = try await core.createText(title: nil, body: "5", kind: .text, collectionId: nil)
        try await core.delete(ids: [t])
        _ = try await core.recordClip(NewClip(content: .text("c1"), sourceApp: nil))
        _ = try await core.recordClip(NewClip(content: .text("c2"), sourceApp: nil))
        let c = try await core.counts()
        XCTAssertEqual(c, LibraryCounts(all: 4, unsorted: 1, byCollection: [a: 2, b: 1], history: 2, trash: 1))
        let colls = try await core.collections()
        XCTAssertEqual(colls.first { $0.id == a }?.count, 2)
        XCTAssertEqual(colls.first { $0.id == b }?.count, 1)
    }

    func testEditsEmitLibraryChanged() async throws {
        // Case: each library mutation while recording events.
        // Expected: at least one libraryChanged after each (waited for with a deadline).
        let core = try makeCore("Mac")
        let rec = EventRecorder(core)
        let id = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        await rec.wait("libraryChanged after create") { $0 == .libraryChanged }
        let steps: [(String, () async throws -> Void)] = [
            ("update", { try await core.update(id: id, title: "y", body: nil, notes: nil) }),
            ("tags", { try await core.setTags(id: id, tags: ["t"]) }),
            ("pin", { try await core.setPinned(id: id, pinned: true) }),
            ("delete", { try await core.delete(ids: [id]) }),
            ("restore", { try await core.restore(ids: [id]) }),
            ("collection", { _ = try await core.createCollection(name: "C", parentId: nil) }),
        ]
        for (label, step) in steps {
            let before = rec.all.filter { $0 == .libraryChanged }.count
            try await step()
            await eventually("libraryChanged after \(label)") { rec.all.filter { $0 == .libraryChanged }.count > before }
        }
    }

    func testAppSideEventsAfterGroupAndSettingsCalls() async throws {
        // Case: updateSettings, setNetworkAllowed, setForeground, createGroup, setPersonName, renameThisDevice, changePassword, addPeer.
        // Expected: the events RustCore emits itself: syncStatusChanged / membersChanged after each.
        let core = try makeCore("Mac")
        let rec = EventRecorder(core)
        func count(_ e: CoreEvent) -> Int { rec.all.filter { $0 == e }.count }
        let steps: [(String, CoreEvent, () async throws -> Void)] = [
            ("updateSettings", .syncStatusChanged, { try await core.updateSettings(Settings()) }),
            ("setNetworkAllowed", .syncStatusChanged, { await core.setNetworkAllowed(true) }),
            ("setForeground", .syncStatusChanged, { await core.setForeground(true) }),
            ("createGroup", .membersChanged, { try await core.createGroup(password: "correct horse battery", personName: "Wen") }),
            ("setPersonName", .membersChanged, { try await core.setPersonName("Wen X") }),
            ("renameThisDevice", .membersChanged, { try await core.renameThisDevice("Office Mac") }),
            ("changePassword", .membersChanged, { try await core.changePassword("another long password") }),
            ("addPeer", .syncStatusChanged, { try await core.addPeer(host: "127.0.0.1", port: 9) }),
        ]
        for (label, event, step) in steps {
            let before = count(event)
            try await step()
            await eventually("\(event) after \(label)") { count(event) > before }
        }
    }

    func testSaveEditKeepsWhatWasWrittenMeanwhile() async throws {
        // Case: two edits begin with title "Pie", text "Bake at 180"; meanwhile both change to "Plum pie",
        //       "Bake at 170"; the first saves only a text, the second only a title.
        // Expected: a conflict on the text, "Bake at 175" / "Bake at 170"; after keeping the first, one on
        //       the title, "Apple pie" / "Plum pie", the text unchanged. An edit begun after that settles it.
        let core = try makeCore("Mac")
        let id = try await core.createText(title: "Pie", body: "Bake at 180", kind: .text, collectionId: nil)
        let start = try await core.favorite(id: id)
        try await core.update(id: id, title: "Plum pie", body: "Bake at 170", notes: nil)
        try await core.saveEdit(from: start, title: nil, body: "Bake at 175", notes: nil)
        var d = try await core.favorite(id: id)
        XCTAssertEqual(d.conflict.map { [$0.field, $0.a.text, $0.b.text] }, ["body", "Bake at 175", "Bake at 170"])
        try await core.resolveConflict(favoriteId: id, choice: .a)
        try await core.saveEdit(from: start, title: "Apple pie", body: nil, notes: nil)
        d = try await core.favorite(id: id)
        XCTAssertEqual(d.conflict.map { [$0.field, $0.a.text, $0.b.text] }, ["title", "Apple pie", "Plum pie"])
        XCTAssertEqual(d.body, "Bake at 175")
        try await core.saveEdit(from: d, title: "Pies", body: nil, notes: nil)
        d = try await core.favorite(id: id)
        XCTAssertEqual(d.summary.title, "Pies")
        XCTAssertNil(d.conflict)
    }
}
