import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// History → Favorites through `RustCore` (the real core): "Save to collection" for a selection
/// (`saveClips`), bookmarks resolved by the app for file clips, the Team flag, the star turned off
/// in History (`unfavoriteClip`) with Undo, and the mapping of per-clip outcomes.
final class HistoryFavoritesBridgeTests: RustCoreTestCase {
    private func write(_ name: String, _ bytes: Data, in dir: URL) throws -> URL {
        let u = dir.appendingPathComponent(name)
        try bytes.write(to: u)
        return u
    }

    private func clip(_ core: RustCore, _ id: String) async throws -> HistoryClip {
        let all = try await core.history(search: "")
        return try XCTUnwrap(all.first { $0.id == id })
    }

    func testBatchOfEveryKindLandsInTheCollection() async throws {
        // Case: text, link, code, a pasted PNG (image bytes), a PDF and an MP4 copied in Finder are
        //       selected and saved to "Trip" in one call.
        // Expected: saved 6 and nothing else; 6 favorite ids; each favorite is in Trip with the
        //           clip's kind (text, link, code, image, file, video); the files keep their bytes;
        //           every clip shows the star and not Team.
        let core = try makeCore("Mac")
        let dir = tempDir("files")
        let pdf = try write("tickets.pdf", Data("%PDF tickets".utf8), in: dir)
        let mp4 = try write("beach.mp4", Data("mp4 waves".utf8), in: dir)
        let png = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3])
        var ids: [String] = []
        for content: NewClip.Content in [.text("Gate B12"), .link("https://example.com/hotel"), .code("let gate = \"B12\""),
                                          .imageData(png, mime: "image/png"),
                                          .file(url: pdf, bookmark: nil, nameOnly: false), .file(url: mp4, bookmark: nil, nameOnly: false)] {
            ids.append(try unwrap(try await core.recordClip(NewClip(content: content, sourceApp: nil))))
        }
        let trip = try await core.createCollection(name: "Trip", parentId: nil)
        let r = try await core.saveClips(ids: ids, toCollection: trip)
        XCTAssertEqual([r.saved, r.moved, r.alreadyThere, r.notDownloaded, r.missing, r.failed], [6, 0, 0, 0, 0, 0])
        XCTAssertEqual(r.favoriteIds.count, 6)
        let kinds: [FavoriteKind] = [.text, .link, .code, .image, .file, .video]
        for (fav, kind) in zip(r.favoriteIds, kinds) {
            let d = try await core.favorite(id: fav)
            XCTAssertEqual(d.summary.collectionId, trip, "\(kind)")
            XCTAssertEqual(d.summary.kind, kind)
        }
        let pdfFav = try await core.favorite(id: r.favoriteIds[4])
        XCTAssertEqual(try Data(contentsOf: try XCTUnwrap(pdfFav.fileURL)), Data("%PDF tickets".utf8))
        for id in ids {
            let c = try await clip(core, id)
            XCTAssertEqual([c.favorited, c.favoriteTeam], [true, false], c.text)
        }
    }

    func testAFileClipIsSavedThroughItsBookmarkAfterAMove() async throws {
        // Case: a file clip with a real bookmark; the file moves to another folder (old path gone);
        //       it is saved to Unsorted with "Save to collection".
        // Expected: saved 1 (not missing): RustCore resolved the bookmark; the favorite keeps the
        //           recorded name and the moved file's bytes; the clip is not marked missing.
        let core = try makeCore("Mac")
        let f = try write("Deck.key", Data("deck".utf8), in: tempDir("from"))
        let bm = try XCTUnwrap(Bookmarks.make(for: f))
        let id = try unwrap(try await core.recordClip(NewClip(content: .file(url: f, bookmark: bm, nameOnly: false), sourceApp: nil)))
        try FileManager.default.moveItem(at: f, to: tempDir("to").appendingPathComponent("Deck final.key"))
        let r = try await core.saveClips(ids: [id], toCollection: nil)
        XCTAssertEqual(r.saved, 1)
        let fav = try await core.favorite(id: r.favoriteIds[0])
        XCTAssertEqual(fav.filename, "Deck.key")
        XCTAssertEqual(try Data(contentsOf: try XCTUnwrap(fav.fileURL)), Data("deck".utf8))
        let c = try await clip(core, id)
        XCTAssertFalse(c.sourceMissing)
    }

    func testAGoneFileAndAnAlreadyFavoritedClipInOneBatch() async throws {
        // Case: [starred text (Unsorted), file deleted from disk, new link] saved to "Work"; then
        //       the same three again.
        // Expected: first: moved 1, missing 1, saved 1; the file clip is marked missing. Second:
        //           alreadyThere 2, missing 1. Favorites holds 2.
        let core = try makeCore("Mac")
        let t = try unwrap(try await core.recordClip(NewClip(content: .text("keep me"), sourceApp: nil)))
        let gone = try write("gone.pdf", Data("x".utf8), in: tempDir("files"))
        let g = try unwrap(try await core.recordClip(NewClip(content: .file(url: gone, bookmark: nil, nameOnly: false), sourceApp: nil)))
        try FileManager.default.removeItem(at: gone)
        let l = try unwrap(try await core.recordClip(NewClip(content: .link("https://a.example"), sourceApp: nil)))
        _ = try await core.favoriteFromHistory(clipId: t)
        let work = try await core.createCollection(name: "Work", parentId: nil)
        let r = try await core.saveClips(ids: [t, g, l], toCollection: work)
        XCTAssertEqual([r.saved, r.moved, r.alreadyThere, r.missing], [1, 1, 0, 1])
        let gc = try await clip(core, g)
        XCTAssertTrue(gc.sourceMissing)
        let r2 = try await core.saveClips(ids: [t, g, l], toCollection: work)
        XCTAssertEqual([r2.saved, r2.moved, r2.alreadyThere, r2.missing], [0, 0, 2, 1])
        let all = try await core.counts().all
        XCTAssertEqual(all, 2)
    }

    func testTeamFlagAndUnfavoriteWithUndo() async throws {
        // Case: a text clip saved to a Team collection "Family"; the star is turned off; Undo
        //       (restore); the favorite is then deleted in Favorites.
        // Expected: favoriteTeam true while starred; unfavoriteClip returns the favorite id and the
        //           star goes off (favorited false, favoriteTeam false); the favorite is in Recently
        //           Deleted; restore → star and Team back; a delete in Favorites turns the star off.
        let core = try makeCore("Mac")
        let id = try unwrap(try await core.recordClip(NewClip(content: .text("Wi-Fi: sunflower42"), sourceApp: nil)))
        let family = try await core.createCollection(name: "Family", parentId: nil)
        try await core.setCollectionTeam(id: family, team: true)
        let fav = try await core.saveClips(ids: [id], toCollection: family).favoriteIds[0]
        var c = try await clip(core, id)
        XCTAssertEqual([c.favorited, c.favoriteTeam], [true, true])
        let removed = try await core.unfavoriteClip(id: id)
        XCTAssertEqual(removed, fav)
        c = try await clip(core, id)
        XCTAssertEqual([c.favorited, c.favoriteTeam], [false, false])
        let trash = try await core.trash().map(\.id)
        XCTAssertEqual(trash, [fav])
        try await core.restore(ids: [fav])
        c = try await clip(core, id)
        XCTAssertEqual([c.favorited, c.favoriteTeam], [true, true])
        try await core.delete(ids: [fav])
        c = try await clip(core, id)
        XCTAssertFalse(c.favorited)
        let again = try await core.unfavoriteClip(id: id)
        XCTAssertNil(again)
    }

    func testErrors() async throws {
        // Case: saveClips to a collection id that doesn't exist; unfavoriteClip of an unknown id.
        // Expected: .notFound both times; the clip stays unstarred.
        let core = try makeCore("Mac")
        let id = try unwrap(try await core.recordClip(NewClip(content: .text("x"), sourceApp: nil)))
        let ghost = String(repeating: "a", count: 32)
        do { _ = try await core.saveClips(ids: [id], toCollection: ghost); XCTFail("expected notFound") }
        catch let e as CoreError { XCTAssertEqual(e, .notFound) }
        do { _ = try await core.unfavoriteClip(id: String(repeating: "0", count: 32)); XCTFail("expected notFound") }
        catch let e as CoreError { XCTAssertEqual(e, .notFound) }
        let c = try await clip(core, id)
        XCTAssertFalse(c.favorited)
    }

    func testMappingOfOutcomes() {
        // Case: one FfiClipSave of every outcome.
        // Expected: each counted once in its field (sourceMissing and notFound both as missing);
        //           favoriteIds = saved, moved, alreadyThere ids in order.
        let out: [FfiClipSave] = [
            FfiClipSave(clipId: "c1", outcome: .saved(result: FfiSaveResult(favoriteId: "f1", alreadyIn: nil))),
            FfiClipSave(clipId: "c2", outcome: .moved(favoriteId: "f2")),
            FfiClipSave(clipId: "c3", outcome: .alreadyThere(favoriteId: "f3")),
            FfiClipSave(clipId: "c4", outcome: .notDownloaded),
            FfiClipSave(clipId: "c5", outcome: .sourceMissing),
            FfiClipSave(clipId: "c6", outcome: .notFound),
            FfiClipSave(clipId: "c7", outcome: .failed(message: "disk full")),
        ]
        XCTAssertEqual(Map.saveClips(out), SaveClipsResult(saved: 1, moved: 1, alreadyThere: 1, notDownloaded: 1, missing: 2, failed: 1,
                                                           favoriteIds: ["f1", "f2", "f3"]))
        XCTAssertEqual(Map.saveClips([]), SaveClipsResult())
    }
}
