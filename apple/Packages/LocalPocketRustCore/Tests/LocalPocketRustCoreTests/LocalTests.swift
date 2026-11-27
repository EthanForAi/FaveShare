import XCTest
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// One `RustCore` on its own: library, collections, history, counts, settings, errors, files.
final class LocalTests: RustCoreTestCase {
    // Case: a real core "Studio Mac": create collection Work, a note in it and an unsorted link;
    // query, edit, tag, pin, count; rename and delete the collection; delete, restore, delete and
    // purge the note.
    // Expected: deviceName "Studio Mac", 32-char id; both favorites listed; note subtitle "Orders
    // ship in 2 days", onlyHere, no local state, in Work; unsorted/links filters give the link,
    // "ship" gives the note; edits read back (title "Shipping", notes, tags, origin, one savedHere
    // delivery, no conflict).
    // Expected: counts all 2 / unsorted 1 / Work 1; rename gives ["Office"]; deleting the
    // collection leaves unsorted 2; trash holds the note with 30 days left; after purge all 1,
    // trash 0.
    func testLibraryCollectionsAndCounts() async throws {
        let core = try makeCore("Studio Mac")
        let rec = EventRecorder(core)
        XCTAssertEqual(core.deviceName, "Studio Mac")
        XCTAssertEqual(core.deviceId.count, 32)

        let work = try await core.createCollection(name: "Work", parentId: nil)
        let note = try await core.createText(title: nil, body: "Orders ship\nin 2 days", kind: .text, collectionId: work)
        let link = try await core.createText(title: "Pricing", body: "https://x.example/p", kind: .link, collectionId: nil)
        await rec.wait("libraryChanged") { $0 == .libraryChanged }

        let all = try await core.favorites(FavoriteQuery())
        XCTAssertEqual(Set(all.map(\.id)), [note, link])
        let n = try XCTUnwrap(all.first { $0.id == note })
        XCTAssertEqual(n.subtitle, "Orders ship in 2 days")
        XCTAssertEqual(n.delivery, .onlyHere)
        XCTAssertEqual(n.localState, .none)
        XCTAssertEqual(n.collectionId, work)
        let unsorted = try await core.favorites(FavoriteQuery(unsortedOnly: true))
        XCTAssertEqual(unsorted.map(\.id), [link])
        let links = try await core.favorites(FavoriteQuery(kind: .links))
        XCTAssertEqual(links.map(\.id), [link])
        let found = try await core.favorites(FavoriteQuery(text: "ship"))
        XCTAssertEqual(found.map(\.id), [note])

        try await core.update(id: note, title: "Shipping", body: nil, notes: "ask first")
        try await core.setTags(id: note, tags: ["support"])
        try await core.setPinned(id: link, pinned: true)
        let d = try await core.favorite(id: note)
        XCTAssertEqual(d.summary.title, "Shipping")
        XCTAssertEqual(d.notes, "ask first")
        XCTAssertEqual(d.tags, ["support"])
        XCTAssertEqual(d.originDeviceName, "Studio Mac")
        XCTAssertEqual(d.deliveries.count, 1)
        XCTAssertEqual(d.deliveries.first?.code, .savedHere)
        XCTAssertNil(d.conflict)

        var counts = try await core.counts()
        XCTAssertEqual(counts.all, 2)
        XCTAssertEqual(counts.unsorted, 1)
        XCTAssertEqual(counts.byCollection[work], 1)
        let v1 = try await core.collections().first?.count
        XCTAssertEqual(v1, 1)

        try await core.renameCollection(id: work, name: "Office")
        let v2 = try await core.collections().map(\.name)
        XCTAssertEqual(v2, ["Office"])
        try await core.deleteCollection(id: work, deleteContents: false)
        counts = try await core.counts()
        XCTAssertEqual(counts.unsorted, 2)

        try await core.delete(ids: [note])
        let v3 = try await core.trash().map(\.id)
        XCTAssertEqual(v3, [note])
        let v4 = try await core.trash().first?.daysLeft
        XCTAssertEqual(v4, 30)
        try await core.restore(ids: [note])
        try await core.delete(ids: [note])
        try await core.purge(ids: [note])
        counts = try await core.counts()
        XCTAssertEqual(counts.all, 1)
        XCTAssertEqual(counts.trash, 0)
    }

    // Case: invalid calls on a core with no group: unknown and malformed ids, blank note, short
    // password, missing import file, removing a member.
    // Expected: .notFound twice, .invalid("Write something first."), .invalid("Use at least 10
    // characters."), .sourceMissing, .noGroup; sync phase .noGroup; groupState has no group and
    // only this device.
    func testErrorsMapToCoreError() async throws {
        let core = try makeCore("Mac")
        do { _ = try await core.favorite(id: String(repeating: "0", count: 32)); XCTFail() } catch let e as CoreError { XCTAssertEqual(e, .notFound) }
        do { _ = try await core.favorite(id: "bogus"); XCTFail() } catch let e as CoreError { XCTAssertEqual(e, .notFound) }
        do { _ = try await core.createText(title: nil, body: " ", kind: .text, collectionId: nil); XCTFail() } catch let e as CoreError {
            XCTAssertEqual(e, .invalid("Write something first."))
        }
        do { try await core.createGroup(password: "short"); XCTFail() } catch let e as CoreError {
            XCTAssertEqual(e, .invalid("Use at least 10 characters."))
        }
        do { _ = try await core.importFile(at: URL(fileURLWithPath: "/nonexistent/a.pdf"), title: nil, collectionId: nil); XCTFail() } catch let e as CoreError {
            XCTAssertEqual(e, .sourceMissing)
        }
        do { try await core.removeMember(deviceId: String(repeating: "a", count: 32)); XCTFail() } catch let e as CoreError {
            XCTAssertEqual(e, .noGroup)
        }
        let s = await core.syncStatus()
        XCTAssertEqual(s.phase, .noGroup)
        let g = try await core.groupState()
        XCTAssertFalse(g.hasGroup)
        XCTAssertEqual(g.members.map(\.isThisDevice), [true])
    }

    // Case: import a 300,000-byte "Price list.pdf" twice, then a long note, keep-offline and
    // maintenance.
    // Expected: first import alreadyIn nil, second "Unsorted"; one duplicate suggestion with both
    // ids; file URL named "Price list.pdf" with the same bytes, local, 300,000 bytes, subtitle "PDF
    // · <size>"; ensureLocal .local for the file and .none for text.
    // Expected: the note's title is "Studio is open Saturday from 10am to 4pm…"; keepOffline true;
    // storage report ≥ 300,000 favorite bytes; file bytes unchanged after maintenance.
    func testFilesAreNamedAndDeduplicated() async throws {
        let core = try makeCore("Mac")
        let src = tempDir("src").appendingPathComponent("Price list.pdf")
        let bytes = Data((0..<300_000).map { UInt8($0 % 251) })
        try bytes.write(to: src)
        let r1 = try await core.importFile(at: src, title: nil, collectionId: nil)
        XCTAssertNil(r1.alreadyIn)
        let r2 = try await core.importFile(at: src, title: "Again", collectionId: nil)
        XCTAssertEqual(r2.alreadyIn, "Unsorted")
        let v5 = try await core.duplicateSuggestions().first?.favoriteIds.sorted()
        XCTAssertEqual(v5, [r1.favoriteId, r2.favoriteId].sorted())

        let url = try unwrap(try await core.fileURL(favoriteId: r1.favoriteId))
        XCTAssertEqual(url.lastPathComponent, "Price list.pdf")
        XCTAssertEqual(try Data(contentsOf: url), bytes)
        let d = try await core.favorite(id: r1.favoriteId)
        XCTAssertEqual(d.fileURL?.lastPathComponent, "Price list.pdf")
        XCTAssertEqual(d.summary.localState, .local)
        XCTAssertEqual(d.summary.byteSize, 300_000)
        XCTAssertEqual(d.summary.subtitle, "PDF · \(ByteCountFormatter.string(fromByteCount: 300_000, countStyle: .file))")
        XCTAssertEqual(d.filename, "Price list.pdf")
        let state = try await core.ensureLocal(favoriteId: r1.favoriteId)
        XCTAssertEqual(state, .local, "a file imported here needs no download")
        let longNote = try await core.createText(title: nil, body: "Studio is open Saturday from 10am to 4pm, closed on Sunday and holidays.", kind: .text, collectionId: nil)
        let textState = try await core.ensureLocal(favoriteId: longNote)
        XCTAssertEqual(textState, AssetLocalState.none)
        let title = try await core.favorite(id: longNote).summary.title
        XCTAssertEqual(title, "Studio is open Saturday from 10am to 4pm…", "default title: ≤ 40 characters at a word boundary")
        try await core.setKeepOffline(favoriteId: r1.favoriteId, keep: true)
        let v6 = try await core.favorite(id: r1.favoriteId).keepOffline
        XCTAssertTrue(v6)
        let report = try await core.storageReport()
        XCTAssertGreaterThanOrEqual(report.favoritesBytes, 300_000)
        try await core.runMaintenance()
        let v7 = try Data(contentsOf: try unwrap(try await core.fileURL(favoriteId: r1.favoriteId)))
        XCTAssertEqual(v7, bytes)
    }

    // Case: record a text clip (and its repeat), a bookmarked file, a name-only file and an image;
    // read contents, star them, and handle a file whose source is gone; then pin, remove and clear.
    // Expected: repeat returns nil; 4 clips; file clip "Report.pdf", "Reference only · 0 bytes
    // copied", kind file; name-only flagged; image text "Image"; "report" finds the file clip;
    // contents are the text, the file path, .unavailable and the cached PNG bytes.
    // Expected: starring gives the text body, the file (still "Report.pdf" with its bytes after a
    // rename) and an image; the clip shows favorited; gone/name-only give .sourceMissing with
    // counts unchanged; pinned clip first; 4 clips after removing one; clear keeps only the pinned
    // clip.
    func testHistoryClipsContentAndStarring() async throws {
        let core = try makeCore("Mac")
        let rec = EventRecorder(core)
        let textId = try await core.recordClip(NewClip(content: .text("hello there"), sourceApp: "com.apple.mail"))
        XCTAssertNotNil(textId)
        let repeatId = try await core.recordClip(NewClip(content: .text("hello there"), sourceApp: nil))
        XCTAssertNil(repeatId, "repeat of the latest clip")
        await rec.wait("historyChanged") { $0 == .historyChanged }

        // A file reference with a bookmark (Direct build).
        let dir = tempDir("files")
        let file = dir.appendingPathComponent("Report.pdf")
        try Data("pdf bytes".utf8).write(to: file)
        let bookmark = try XCTUnwrap(Bookmarks.make(for: file))
        let fileClip = try unwrap(try await core.recordClip(NewClip(content: .file(url: file, bookmark: bookmark, nameOnly: false), sourceApp: "com.apple.finder")))
        // Name only (App Store build).
        let nameOnly = try unwrap(try await core.recordClip(NewClip(content: .file(url: dir.appendingPathComponent("Plan.key"), bookmark: nil, nameOnly: true), sourceApp: nil)))
        // Pathless image.
        let png = try XCTUnwrap(Self.png(width: 40, height: 30))
        let image = try unwrap(try await core.recordClip(NewClip(content: .imageData(png, mime: "image/png"), sourceApp: nil)))

        let h = try await core.history(search: "")
        XCTAssertEqual(h.count, 4)
        let fc = try XCTUnwrap(h.first { $0.id == fileClip })
        XCTAssertEqual(fc.text, "Report.pdf")
        XCTAssertEqual(fc.storedAs, "Reference only · 0 bytes copied")
        XCTAssertEqual(fc.kind, .file)
        XCTAssertTrue(try XCTUnwrap(h.first { $0.id == nameOnly }).nameOnly)
        XCTAssertEqual(try XCTUnwrap(h.first { $0.id == image }).text, "Image")
        let v8 = try await core.history(search: "report").map(\.id)
        XCTAssertEqual(v8, [fileClip])

        // Clip content.
        let v9 = try await core.clipContent(id: textId!)
        XCTAssertEqual(v9, .text("hello there"))
        guard case .file(let resolved) = try await core.clipContent(id: fileClip) else { return XCTFail("file content") }
        XCTAssertEqual(resolved.resolvingSymlinksInPath().path, file.resolvingSymlinksInPath().path)
        let v10 = try await core.clipContent(id: nameOnly)
        XCTAssertEqual(v10, .unavailable)
        guard case .file(let cached) = try await core.clipContent(id: image) else { return XCTFail("cached image") }
        XCTAssertEqual(try Data(contentsOf: cached), png)

        // Starring: text, file (bookmark resolved even after a rename), image.
        let s1 = try await core.favoriteFromHistory(clipId: textId!)
        let v11 = try await core.favorite(id: s1.favoriteId).body
        XCTAssertEqual(v11, "hello there")
        let moved = dir.appendingPathComponent("Report (renamed).pdf")
        try FileManager.default.moveItem(at: file, to: moved)
        let s2 = try await core.favoriteFromHistory(clipId: fileClip)
        let fav = try await core.favorite(id: s2.favoriteId)
        XCTAssertEqual(fav.filename, "Report.pdf")
        XCTAssertEqual(try Data(contentsOf: try XCTUnwrap(fav.fileURL)), Data("pdf bytes".utf8))
        let s3 = try await core.favoriteFromHistory(clipId: image)
        let v12 = try await core.favorite(id: s3.favoriteId).summary.kind
        XCTAssertEqual(v12, .image)
        let v13 = try await core.history(search: "").first { $0.id == textId }!.favorited
        XCTAssertTrue(v13)

        // Missing source: nothing is created (TC05).
        let gone = dir.appendingPathComponent("Gone.pdf")
        try Data("x".utf8).write(to: gone)
        let goneClip = try unwrap(try await core.recordClip(NewClip(content: .file(url: gone, bookmark: Bookmarks.make(for: gone), nameOnly: false), sourceApp: nil)))
        try FileManager.default.removeItem(at: gone)
        let before = try await core.counts().all
        do { _ = try await core.favoriteFromHistory(clipId: goneClip); XCTFail() } catch let e as CoreError { XCTAssertEqual(e, .sourceMissing) }
        let v14 = try await core.counts().all
        XCTAssertEqual(v14, before)
        let v15 = try await core.clipContent(id: goneClip)
        XCTAssertEqual(v15, .unavailable)
        let v16 = try await core.history(search: "").first { $0.id == goneClip }!.sourceMissing
        XCTAssertTrue(v16)
        do { _ = try await core.favoriteFromHistory(clipId: nameOnly); XCTFail() } catch let e as CoreError { XCTAssertEqual(e, .sourceMissing) }

        // Pin, remove, clear (pinned stay), counts.
        try await core.setClipPinned(id: textId!, pinned: true)
        let v17 = try await core.history(search: "").first?.id
        XCTAssertEqual(v17, textId)
        try await core.removeClips(ids: [image])
        let v18 = try await core.counts().history
        XCTAssertEqual(v18, 4)
        try await core.clearHistory()
        let v19 = try await core.history(search: "").map(\.id)
        XCTAssertEqual(v19, [textId!])
    }

    // Case: change every setting, record clips from an excluded app and with history off, then
    // pause and resume sync in a group.
    // Expected: defaults equal Settings(); changed settings read back equal; both clips return nil;
    // cache limit is 1024 MiB in bytes; paused → phase .paused and no discovery info; resumed →
    // discovery info has a "g" TXT key.
    func testSettingsRoundTrip() async throws {
        let core = try makeCore("Mac")
        var s = await core.settings()
        XCTAssertEqual(s, Settings())
        s.historyRetentionDays = 90
        s.historyCacheLimitMB = 1024
        s.excludedApps = ["com.agilebits.onepassword7"]
        s.phoneAutoDownloadMB = -1
        s.checkClipboardOnOpen = false
        s.skipConcealed = false
        try await core.updateSettings(s)
        let v20 = await core.settings()
        XCTAssertEqual(v20, s)
        // Excluded apps are not recorded; history off records nothing.
        let v21 = try await core.recordClip(NewClip(content: .text("pw"), sourceApp: "com.agilebits.onepassword7"))
        XCTAssertNil(v21)
        s.historyEnabled = false
        try await core.updateSettings(s)
        let v22 = try await core.recordClip(NewClip(content: .text("anything"), sourceApp: nil))
        XCTAssertNil(v22)
        let v23 = try await core.storageReport().historyCacheLimitBytes
        XCTAssertEqual(v23, 1024 * 1_048_576)
        // Pause shows in the sync status once in a group.
        try await core.createGroup(password: "correct horse battery")
        s.syncPaused = true
        try await core.updateSettings(s)
        let v24 = await core.syncStatus().phase
        XCTAssertEqual(v24, .paused)
        // Paused: nothing advertised; resumed: advertised again right away (SyncCoordinator
        // re-queries discoveryInfo() on syncStatusChanged).
        await eventually("advert withdrawn") { await core.discoveryInfo() == nil }
        s.syncPaused = false
        try await core.updateSettings(s)
        let info = await core.discoveryInfo()
        XCTAssertNotNil(info?.txt["g"])
    }

    // Case: import a 1600×800 PNG with thumbnails on, then ask for a thumbnail of a text note.
    // Expected: a JPEG thumbnail whose longer side is between 1 and 512 px; generate for the note
    // returns false.
    func testThumbnailForImportedImage() async throws {
        let core = try makeCore("Mac", thumbnails: true)
        let url = tempDir("img").appendingPathComponent("Banner.png")
        try XCTUnwrap(Self.png(width: 1600, height: 800)).write(to: url)
        let r = try await core.importFile(at: url, title: nil, collectionId: nil)
        await core.waitForThumbnails()
        let s = try await core.favorite(id: r.favoriteId).summary
        let thumb = try XCTUnwrap(s.thumbnailURL, "thumbnail stored")
        let src = try XCTUnwrap(CGImageSourceCreateWithURL(thumb as CFURL, nil))
        XCTAssertEqual(CGImageSourceGetType(src) as String?, UTType.jpeg.identifier)
        let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any]
        let w = props?[kCGImagePropertyPixelWidth] as? Int ?? 0, h = props?[kCGImagePropertyPixelHeight] as? Int ?? 0
        XCTAssertLessThanOrEqual(max(w, h), 512)
        XCTAssertGreaterThan(max(w, h), 0)
        // Text favorites and favorites from other devices never get one.
        let note = try await core.createText(title: nil, body: "x", kind: .text, collectionId: nil)
        let made = await core.thumbnails?.generate(favoriteId: note)
        XCTAssertEqual(made, false)
    }

    /// Opt-in (`LP_KEYCHAIN_TESTS=1`): the Keychain can prompt or fail for unsigned test runners.
    // Case: only with LP_KEYCHAIN_TESTS=1: get, set, overwrite and delete a key in the real
    // Keychain.
    // Expected: nil, then [1,2,3], then [4], then nil after delete; a second delete does not throw.
    // Skipped otherwise.
    func testKeychainStoreRoundTrip() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["LP_KEYCHAIN_TESTS"] == "1", "set LP_KEYCHAIN_TESTS=1")
        let store = KeychainSecretStore(service: "com.localpocket.core.tests")
        let key = "lp.test.\(UUID().uuidString.prefix(8))"
        XCTAssertNil(try store.get(key: key))
        try store.set(key: key, value: Data([1, 2, 3]))
        XCTAssertEqual(try store.get(key: key), Data([1, 2, 3]))
        try store.set(key: key, value: Data([4]))
        XCTAssertEqual(try store.get(key: key), Data([4]))
        try store.delete(key: key)
        XCTAssertNil(try store.get(key: key))
        try store.delete(key: key)
    }

    static func png(width: Int, height: Int) -> Data? {
        guard let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        ctx.setFillColor(CGColor(red: 0.2, green: 0.5, blue: 0.9, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        ctx.setFillColor(CGColor(red: 1, green: 0.8, blue: 0.1, alpha: 1))
        ctx.fill(CGRect(x: width / 4, y: height / 4, width: width / 2, height: height / 2))
        guard let img = ctx.makeImage() else { return nil }
        let data = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, img, nil)
        return CGImageDestinationFinalize(dest) ? data as Data : nil
    }
}
