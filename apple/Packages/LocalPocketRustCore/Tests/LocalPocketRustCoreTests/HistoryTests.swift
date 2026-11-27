import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// Clipboard history through `RustCore`: every clip kind, repeats, bookmarks that go stale or
/// point nowhere, starring, pin/remove/clear and the missing-id paths.
final class HistoryTests: RustCoreTestCase {
    let missingId = String(repeating: "0", count: 32)

    /// Waits until the wall clock is in a later millisecond, so the next clip's `copied_at` is
    /// strictly newer (the core orders history by that millisecond).
    private func nextMillisecond() async {
        let start = Int64(Date().timeIntervalSince1970 * 1000)
        while Int64(Date().timeIntervalSince1970 * 1000) <= start { try? await Task.sleep(for: .milliseconds(1)) }
    }

    private func write(_ name: String, _ bytes: Data, in dir: URL) throws -> URL {
        let u = dir.appendingPathComponent(name)
        try bytes.write(to: u)
        return u
    }

    func testRecordLinkAndCodeClips() async throws {
        // Case: a link clip (41 bytes) and a code clip.
        // Expected: kinds .link/.code; storedAs "Text · 41 bytes" and "Text · 13 characters"; byteSize = UTF-8 length.
        let core = try makeCore("Mac")
        let url = "https://docs.northwind.example/onboarding"
        let l = try unwrap(try await core.recordClip(NewClip(content: .link(url), sourceApp: "com.apple.Safari")))
        await nextMillisecond()
        let c = try unwrap(try await core.recordClip(NewClip(content: .code("npm run build"), sourceApp: "com.apple.Terminal")))
        let h = try await core.history(search: "")
        let lc = try XCTUnwrap(h.first { $0.id == l }), cc = try XCTUnwrap(h.first { $0.id == c })
        XCTAssertEqual(lc.kind, .link)
        XCTAssertEqual(lc.text, url)
        XCTAssertEqual(lc.storedAs, "Text · 41 bytes")
        XCTAssertEqual(lc.byteSize, 41)
        XCTAssertEqual(lc.sourceApp, "com.apple.Safari")
        XCTAssertEqual(cc.kind, .code)
        XCTAssertEqual(cc.storedAs, "Text · 13 characters")
        XCTAssertEqual(h.map(\.id), [c, l], "newest first")
        let lv = try await core.clipContent(id: l)
        XCTAssertEqual(lv, .text(url))
        let cv = try await core.clipContent(id: c)
        XCTAssertEqual(cv, .text("npm run build"))
    }

    func testRepeatRulesSameTextDifferentKinds() async throws {
        // Case: "abc" as text, then "abc" as link, then "abc" as link again, then "abc" as text.
        // Expected: ids, ids, nil (repeat of the latest), id (text after link is new). 3 clips.
        let core = try makeCore("Mac")
        let a = try await core.recordClip(NewClip(content: .text("abc"), sourceApp: nil))
        let b = try await core.recordClip(NewClip(content: .link("abc"), sourceApp: nil))
        let c = try await core.recordClip(NewClip(content: .link("abc"), sourceApp: nil))
        let d = try await core.recordClip(NewClip(content: .text("abc"), sourceApp: nil))
        XCTAssertNotNil(a)
        XCTAssertNotNil(b)
        XCTAssertNil(c)
        XCTAssertNotNil(d)
        let n = try await core.counts().history
        XCTAssertEqual(n, 3)
    }

    func testRepeatOfAnOlderClipIsANewClip() async throws {
        // Case: "a", "b", "a".
        // Expected: three ids (only a repeat of the LATEST clip is merged).
        let core = try makeCore("Mac")
        var ids: [String?] = []
        for t in ["a", "b", "a"] { ids.append(try await core.recordClip(NewClip(content: .text(t), sourceApp: nil))) }
        XCTAssertEqual(ids.compactMap { $0 }.count, 3)
    }

    func testTwoDifferentImagesAreTwoClips() async throws {
        // Case: two different PNGs one after the other (both read "Image").
        // Expected: two clips (they differ in bytes).
        let core = try makeCore("Mac")
        let p1 = try XCTUnwrap(LocalTests.png(width: 4, height: 4)), p2 = try XCTUnwrap(LocalTests.png(width: 8, height: 4))
        let a = try await core.recordClip(NewClip(content: .imageData(p1, mime: "image/png"), sourceApp: nil))
        let b = try await core.recordClip(NewClip(content: .imageData(p2, mime: "image/png"), sourceApp: nil))
        XCTAssertNotNil(a)
        XCTAssertNotNil(b)
        let h = try await core.history(search: "")
        XCTAssertEqual(h.map(\.text), ["Image", "Image"])
        XCTAssertEqual(h.map(\.kind), [.image, .image])
        XCTAssertTrue(h.allSatisfy { $0.storedAs.hasPrefix("Temporary copy · ") }, "\(h.map(\.storedAs))")
    }

    func testEmptyTextClip() async throws {
        // Case: recordClip with "" text, as text, link and code.
        // Expected: (Build 5: the core refuses it on purpose, lp-store history.rs "empty clip")
        // .invalid("empty clip") each time, and history stays empty.
        let core = try makeCore("Mac")
        for content in [NewClip.Content.text(""), .link(""), .code("")] {
            let e = await caught { _ = try await core.recordClip(NewClip(content: content, sourceApp: nil)) }
            XCTAssertEqual(e, .invalid("empty clip"), "\(content)")
        }
        let n = try await core.counts().history
        XCTAssertEqual(n, 0)
    }

    func testSearchIsCaseInsensitiveAndTrimmed() async throws {
        // Case: clips "Hello World" and "goodbye"; searches "hello", "  WORLD ", "o", "zzz".
        // Expected: [hello], [hello], both, [].
        let core = try makeCore("Mac")
        let h = try unwrap(try await core.recordClip(NewClip(content: .text("Hello World"), sourceApp: nil)))
        let g = try unwrap(try await core.recordClip(NewClip(content: .text("goodbye"), sourceApp: nil)))
        let rows: [(String, Set<String>)] = [("hello", [h]), ("  WORLD ", [h]), ("o", [h, g]), ("zzz", [])]
        for (q, expected) in rows {
            let got = Set(try await core.history(search: q).map(\.id))
            XCTAssertEqual(got, expected, "'\(q)'")
        }
    }

    func testFileClipWithoutBookmarkUsesThePath() async throws {
        // Case: a file clip recorded without a bookmark (path only); then the file is deleted.
        // Expected: clipContent .file(path) and starring works while it exists; afterwards .unavailable,
        // the clip is marked source missing ("Reference — source missing") and starring throws .sourceMissing.
        let core = try makeCore("Mac")
        let dir = tempDir("files")
        let f = try write("Plan.pdf", Data("plan".utf8), in: dir)
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: nil, nameOnly: false), sourceApp: nil)))
        let c1 = try await core.clipContent(id: id)
        XCTAssertEqual(c1, .file(URL(fileURLWithPath: f.path)))
        let saved = try await core.favoriteFromHistory(clipId: id)
        XCTAssertNil(saved.alreadyIn)
        let fav = try await core.favorite(id: saved.favoriteId)
        XCTAssertEqual(fav.filename, "Plan.pdf")
        XCTAssertEqual(fav.summary.kind, .file)
        try FileManager.default.removeItem(at: f)
        let c2 = try await core.clipContent(id: id)
        XCTAssertEqual(c2, .unavailable)
        let clip = try await core.history(search: "").first { $0.id == id }
        XCTAssertEqual(clip?.sourceMissing, true)
        XCTAssertEqual(clip?.storedAs, "Reference — source missing")
        XCTAssertEqual(clip?.favorited, true)
    }

    func testFileClipWithGarbageBookmarkFallsBackToThePath() async throws {
        // Case: a file clip whose bookmark bytes are garbage, file still at its path.
        // Expected: clipContent .file(path); favoriteFromHistory imports the file (bookmark ignored).
        let core = try makeCore("Mac")
        let f = try write("Notes.txt", Data("n".utf8), in: tempDir("files"))
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: Data([1, 2, 3, 4]), nameOnly: false), sourceApp: nil)))
        let c = try await core.clipContent(id: id)
        XCTAssertEqual(c, .file(URL(fileURLWithPath: f.path)))
        let saved = try await core.favoriteFromHistory(clipId: id)
        let data = try Data(contentsOf: try unwrap(try await core.fileURL(favoriteId: saved.favoriteId)))
        XCTAssertEqual(data, Data("n".utf8))
    }

    func testFileClipBookmarkFollowsAMoveToAnotherFolder() async throws {
        // Case: a file clip with a real bookmark; the file is moved into another folder (old path gone).
        // Expected: clipContent returns the NEW location; starring imports the moved file's bytes
        // under the recorded name.
        let core = try makeCore("Mac")
        let f = try write("Deck.key", Data("deck".utf8), in: tempDir("from"))
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: bm, nameOnly: false), sourceApp: nil)))
        let moved = tempDir("to").appendingPathComponent("Deck final.key")
        try FileManager.default.moveItem(at: f, to: moved)
        guard case .file(let u) = try await core.clipContent(id: id) else { return XCTFail("file expected") }
        XCTAssertEqual(u.resolvingSymlinksInPath().path, moved.resolvingSymlinksInPath().path)
        let saved = try await core.favoriteFromHistory(clipId: id)
        let fav = try await core.favorite(id: saved.favoriteId)
        XCTAssertEqual(fav.filename, "Deck.key")
        XCTAssertEqual(try Data(contentsOf: try XCTUnwrap(fav.fileURL)), Data("deck".utf8))
    }

    func testFileClipWhoseBookmarkPointsNowhereButPathIsBack() async throws {
        // Case: file deleted (bookmark now points nowhere), then a new file written at the recorded path.
        // Expected: clipContent .file(at the recorded path); starring saves the new bytes.
        let core = try makeCore("Mac")
        let dir = tempDir("files")
        let f = try write("a.txt", Data("old".utf8), in: dir)
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: bm, nameOnly: false), sourceApp: nil)))
        try FileManager.default.removeItem(at: f)
        _ = try write("a.txt", Data("new".utf8), in: dir)
        guard case .file(let u) = try await core.clipContent(id: id) else { return XCTFail("file expected") }
        XCTAssertEqual(u.resolvingSymlinksInPath().path, f.resolvingSymlinksInPath().path)
        let saved = try await core.favoriteFromHistory(clipId: id)
        let data = try Data(contentsOf: try unwrap(try await core.fileURL(favoriteId: saved.favoriteId)))
        XCTAssertEqual(data, Data("new".utf8))
    }

    func testFileClipOfAZeroByteFile() async throws {
        // Case: a 0-byte file copied, then starred.
        // Expected: clip byteSize 0; the favorite has byteSize 0 and an empty local file.
        let core = try makeCore("Mac")
        let f = try write("empty.txt", Data(), in: tempDir("files"))
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: Bookmarks.make(for: f), nameOnly: false), sourceApp: nil)))
        let clip = try await core.history(search: "").first { $0.id == id }
        XCTAssertEqual(clip?.byteSize, 0)
        let saved = try await core.favoriteFromHistory(clipId: id)
        let fav = try await core.favorite(id: saved.favoriteId)
        XCTAssertEqual(fav.summary.byteSize, 0)
        XCTAssertEqual(try Data(contentsOf: try XCTUnwrap(fav.fileURL)), Data())
    }

    func testStarringTheSameClipTwice() async throws {
        // Case: favoriteFromHistory twice on the same text clip and on the same file clip; then the
        // text favorite is deleted and the clip starred a third time.
        // Expected: (Build 5, lp-store favorite_from_history: a clip already saved returns its live
        // favorite): the same favorite id both times with alreadyIn nil, 1 favorite each; after
        // the delete a new favorite (a different id).
        let core = try makeCore("Mac")
        let t = try unwrap(try await core.recordClip(NewClip(content: .text("same"), sourceApp: nil)))
        let s1 = try await core.favoriteFromHistory(clipId: t)
        let s2 = try await core.favoriteFromHistory(clipId: t)
        XCTAssertEqual(s2, SaveResult(favoriteId: s1.favoriteId, alreadyIn: nil))
        let f = try write("x.pdf", Data("x".utf8), in: tempDir("files"))
        let fc = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: nil, nameOnly: false), sourceApp: nil)))
        let f1 = try await core.favoriteFromHistory(clipId: fc)
        let f2 = try await core.favoriteFromHistory(clipId: fc)
        XCTAssertNil(f1.alreadyIn)
        XCTAssertEqual(f2, SaveResult(favoriteId: f1.favoriteId, alreadyIn: nil))
        let all = try await core.counts().all
        XCTAssertEqual(all, 2)
        try await core.delete(ids: [s1.favoriteId])
        let s3 = try await core.favoriteFromHistory(clipId: t)
        XCTAssertNotEqual(s3.favoriteId, s1.favoriteId)
        XCTAssertNil(s3.alreadyIn)
    }

    func testStarringLinkAndCodeClipsKeepsTheirKind() async throws {
        // Case: star a link clip and a code clip.
        // Expected: favorites of kind .link / .code with the clip text as body.
        let core = try makeCore("Mac")
        let l = try unwrap(try await core.recordClip(NewClip(content: .link("https://a.example"), sourceApp: nil)))
        let c = try unwrap(try await core.recordClip(NewClip(content: .code("make all"), sourceApp: nil)))
        let fl = try await core.favorite(id: try await core.favoriteFromHistory(clipId: l).favoriteId)
        let fc = try await core.favorite(id: try await core.favoriteFromHistory(clipId: c).favoriteId)
        XCTAssertEqual(fl.summary.kind, .link)
        XCTAssertEqual(fl.body, "https://a.example")
        XCTAssertEqual(fc.summary.kind, .code)
        XCTAssertEqual(fc.body, "make all")
    }

    func testMissingClipIds() async throws {
        // Case: clipContent, favoriteFromHistory, setClipPinned with an unknown id; removeClips with one.
        // Expected: .notFound for the first three; removeClips of unknown ids is a no-op (like MockCore).
        let core = try makeCore("Mac")
        let kept = try unwrap(try await core.recordClip(NewClip(content: .text("keep"), sourceApp: nil)))
        for (label, body) in [("clipContent", { _ = try await core.clipContent(id: self.missingId) }),
                              ("favoriteFromHistory", { _ = try await core.favoriteFromHistory(clipId: self.missingId) }),
                              ("setClipPinned", { try await core.setClipPinned(id: self.missingId, pinned: true) })] as [(String, () async throws -> Void)] {
            let e = await caught(body)
            XCTAssertEqual(e, .notFound, label)
        }
        try await core.removeClips(ids: [missingId])
        try await core.removeClips(ids: [])
        let ids = try await core.history(search: "").map(\.id)
        XCTAssertEqual(ids, [kept])
    }

    func testPinOrderUnpinAndClearKeepsPinned() async throws {
        // Case: clips a, b, c (c newest); pin a; then unpin a; pin b and clear.
        // Expected: [a, c, b]; then [c, b, a]; after clear only [b], pinned.
        let core = try makeCore("Mac")
        var ids: [String] = []
        for t in ["a", "b", "c"] {
            ids.append(try unwrap(try await core.recordClip(NewClip(content: .text(t), sourceApp: nil))))
            await nextMillisecond()
        }
        let (a, b, c) = (ids[0], ids[1], ids[2])
        try await core.setClipPinned(id: a, pinned: true)
        let o1 = try await core.history(search: "").map(\.id)
        XCTAssertEqual(o1, [a, c, b])
        let p = try await core.history(search: "").first?.pinned
        XCTAssertEqual(p, true)
        try await core.setClipPinned(id: a, pinned: false)
        let o2 = try await core.history(search: "").map(\.id)
        XCTAssertEqual(o2, [c, b, a])
        try await core.setClipPinned(id: b, pinned: true)
        try await core.clearHistory()
        let left = try await core.history(search: "")
        XCTAssertEqual(left.map(\.id), [b])
        XCTAssertEqual(left.map(\.pinned), [true])
    }

    func testClipsCopiedInTheSameMillisecondListNewestFirst() async throws {
        // Case: 30 clips recorded back to back (several share a copied_at millisecond).
        // Expected: history lists them newest first, i.e. the reverse of the recording order.
        let core = try makeCore("Mac")
        var ids: [String] = []
        for i in 0..<30 { ids.append(try unwrap(try await core.recordClip(NewClip(content: .text("clip \(i)"), sourceApp: nil)))) }
        let listed = try await core.history(search: "").map(\.id)
        // Fixed in lp-store history `list()` (ties broken by `rowid DESC`).
        XCTAssertEqual(listed, Array(ids.reversed()))
    }

    func testClearHistoryOnEmptyHistory() async throws {
        // Case: clearHistory with no clips.
        // Expected: no error, still 0 clips.
        let core = try makeCore("Mac")
        try await core.clearHistory()
        let n = try await core.counts().history
        XCTAssertEqual(n, 0)
    }

    func testHistoryEventsForEachChange() async throws {
        // Case: record, pin, remove, clear while recording events.
        // Expected: a historyChanged after each step.
        let core = try makeCore("Mac")
        let rec = EventRecorder(core)
        func n() -> Int { rec.all.filter { $0 == .historyChanged }.count }
        var id = ""
        let steps: [(String, () async throws -> Void)] = [
            ("record", { id = try unwrap(try await core.recordClip(NewClip(content: .text("x"), sourceApp: nil))) }),
            ("pin", { try await core.setClipPinned(id: id, pinned: true) }),
            ("record 2", { _ = try await core.recordClip(NewClip(content: .text("y"), sourceApp: nil)) }),
            ("remove", { try await core.removeClips(ids: [id]) }),
            ("clear", { try await core.clearHistory() }),
        ]
        for (label, step) in steps {
            let before = n()
            try await step()
            await eventually("historyChanged after \(label)") { n() > before }
        }
    }

    func testNameOnlyClipContentIsUnavailableWithoutMarkingMissing() async throws {
        // Case: a name-only clip (App Store build) of a file that exists.
        // Expected: clipContent .unavailable; nameOnly true; storedAs "File name only · drag it in to save";
        // sourceMissing stays false (the file is not missing, it was never referenced).
        let core = try makeCore("Mac")
        let f = try write("Plan.key", Data("k".utf8), in: tempDir("files"))
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: nil, nameOnly: true), sourceApp: nil)))
        let c = try await core.clipContent(id: id)
        XCTAssertEqual(c, .unavailable)
        let clip = try unwrap(try await core.history(search: "").first { $0.id == id })
        XCTAssertTrue(clip.nameOnly)
        XCTAssertNil(clip.byteSize)
        XCTAssertEqual(clip.storedAs, "File name only · drag it in to save")
        XCTAssertFalse(clip.sourceMissing)
    }

    func testRetentionAndCacheLimitSettingsAreStored() async throws {
        // Case: retention 7 days, cache 200 MB, history disabled then enabled again.
        // Expected: settings read back exactly; a clip is recorded again once re-enabled.
        let core = try makeCore("Mac")
        var s = Settings(historyEnabled: false, historyRetentionDays: 7, historyCacheLimitMB: 200)
        try await core.updateSettings(s)
        let r1 = await core.settings()
        XCTAssertEqual(r1, s)
        let none = try await core.recordClip(NewClip(content: .text("off"), sourceApp: nil))
        XCTAssertNil(none)
        s.historyEnabled = true
        try await core.updateSettings(s)
        let some = try await core.recordClip(NewClip(content: .text("on"), sourceApp: nil))
        XCTAssertNotNil(some)
        let limit = try await core.storageReport().historyCacheLimitBytes
        XCTAssertEqual(limit, 200 * 1_048_576)
    }
}
