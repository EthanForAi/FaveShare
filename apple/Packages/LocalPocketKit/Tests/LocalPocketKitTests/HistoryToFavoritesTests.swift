import XCTest
@testable import LocalPocketKit

/// History → Favorites in MockCore (the apps' UI tests run on it, so it must behave like the core):
/// `saveClips(ids:toCollection:)`, `unfavoriteClip(id:)`, the live star in `history(search:)`, and
/// the shared toast wording `SaveClipsText`.
///
/// Seeded Mac history, newest first: [0] link · [1] text · [2] image · [3] video · [4] code ·
/// [5] file (source missing).
final class HistoryToFavoritesTests: XCTestCase {
    private func mac() -> MockCore { MockCore(deviceName: "MacBook", kind: .mac) }

    private func clip(_ core: MockCore, _ id: String) async throws -> HistoryClip {
        let all = try await core.history(search: "")
        return try XCTUnwrap(all.first { $0.id == id })
    }

    // MARK: saveClips

    func testBatchSaveOfEveryKindIntoACollection() async throws {
        // Case: select the seeded link, text, image, video and code clips and save them to a new
        //       collection "Recipes" in one call.
        // Expected: saved 5, nothing else counted; 5 favorite ids in clip order; every favorite is in
        //           Recipes with the clip's kind; every clip shows the star, not Team.
        let core = mac()
        let clips = try await core.history(search: "")
        let recipes = try await core.createCollection(name: "Recipes", parentId: nil)
        let picked = [0, 1, 2, 3, 4].map { clips[$0] }
        let r = try await core.saveClips(ids: picked.map(\.id), toCollection: recipes)
        XCTAssertEqual(r, SaveClipsResult(saved: 5, favoriteIds: r.favoriteIds))
        XCTAssertEqual(r.favoriteIds.count, 5)
        for (c, fav) in zip(picked, r.favoriteIds) {
            let d = try await core.favorite(id: fav)
            XCTAssertEqual(d.summary.collectionId, recipes, c.text)
            XCTAssertEqual(d.summary.kind, c.kind)
        }
        let after = try await core.history(search: "")
        XCTAssertEqual(after.map(\.favorited), [true, true, true, true, true, false])
        XCTAssertEqual(after.map(\.favoriteTeam), [false, false, false, false, false, false])
    }

    func testSaveToUnsortedAndToATeamCollection() async throws {
        // Case: save the link to Unsorted (nil), then the text to a Team collection "Family".
        // Expected: the link's favorite has no collection and is not Team; the text's favorite is in
        //           Family and its clip reports favoriteTeam = true.
        let core = mac()
        let clips = try await core.history(search: "")
        let family = try await core.createCollection(name: "Family", parentId: nil)
        try await core.setCollectionTeam(id: family, team: true)
        let a = try await core.saveClips(ids: [clips[0].id], toCollection: nil)
        let b = try await core.saveClips(ids: [clips[1].id], toCollection: family)
        let fa = try await core.favorite(id: a.favoriteIds[0])
        let fb = try await core.favorite(id: b.favoriteIds[0])
        XCTAssertNil(fa.summary.collectionId)
        XCTAssertEqual(fb.summary.collectionId, family)
        let link = try await clip(core, clips[0].id)
        let text = try await clip(core, clips[1].id)
        XCTAssertEqual([link.favorited, link.favoriteTeam], [true, false])
        XCTAssertEqual([text.favorited, text.favoriteTeam], [true, true])
    }

    func testAlreadyFavoritedClipsMoveAndRepeatsCountOnce() async throws {
        // Case: star the code clip (Unsorted), then save [code, code, link] to "Work"; then save the
        //       code clip to Work again.
        // Expected: first call: moved 1 (the starred one, same favorite id), saved 1 (the link), the
        //           repeated id counted once; the code favorite is now in Work. Second call:
        //           alreadyThere 1, same id. Favorites grew by 2 in all.
        let core = mac()
        let clips = try await core.history(search: "")
        let before = try await core.favorites(FavoriteQuery()).count
        let work = try await core.createCollection(name: "Work", parentId: nil)
        let starred = try await core.favoriteFromHistory(clipId: clips[4].id).favoriteId
        let r = try await core.saveClips(ids: [clips[4].id, clips[4].id, clips[0].id], toCollection: work)
        XCTAssertEqual([r.saved, r.moved, r.alreadyThere, r.notSaved], [1, 1, 0, 0])
        XCTAssertEqual(r.favoriteIds.first, starred)
        let moved = try await core.favorite(id: starred)
        XCTAssertEqual(moved.summary.collectionId, work)
        let again = try await core.saveClips(ids: [clips[4].id], toCollection: work)
        XCTAssertEqual(again, SaveClipsResult(alreadyThere: 1, favoriteIds: [starred]))
        let total = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(total, before + 2)
    }

    func testNotDownloadedMissingAndUnknownClipsAreCountedNotSaved() async throws {
        // Case: a picture copied on "iPhone 17" (not downloaded), the seeded file whose source is gone,
        //       an unknown id and the text clip, saved to Unsorted. Then the picture is downloaded
        //       and saved again.
        // Expected: saved 1, notDownloaded 1, missing 2 (source gone + unknown); the picture has no
        //           star. After the download: saved 1 and the picture shows the star.
        let core = mac()
        core.finishClipDownloads = false
        let clips = try await core.history(search: "")
        let pic = core.simulateReceivedClip(kind: .image, data: Data([1, 2, 3]), mime: "image/png")
        let r = try await core.saveClips(ids: [pic, clips[5].id, "no-such-clip", clips[1].id], toCollection: nil)
        XCTAssertEqual([r.saved, r.moved, r.alreadyThere, r.notDownloaded, r.missing, r.failed], [1, 0, 0, 1, 2, 0])
        var p = try await clip(core, pic)
        XCTAssertFalse(p.favorited)
        try await core.downloadClip(id: pic)
        core.simulateClipDownloadFinished(id: pic)
        let r2 = try await core.saveClips(ids: [pic], toCollection: nil)
        XCTAssertEqual(r2.saved, 1)
        p = try await clip(core, pic)
        XCTAssertTrue(p.favorited)
    }

    func testAMissingCollectionThrowsAndSavesNothing() async throws {
        // Case: save the text clip to a collection id that doesn't exist.
        // Expected: CoreError.notFound; the clip has no star; Favorites unchanged.
        let core = mac()
        let clips = try await core.history(search: "")
        let before = try await core.favorites(FavoriteQuery()).count
        await assertThrows(.notFound) { try await core.saveClips(ids: [clips[1].id], toCollection: "ghost") }
        let c = try await clip(core, clips[1].id)
        XCTAssertFalse(c.favorited)
        let after = try await core.favorites(FavoriteQuery()).count
        XCTAssertEqual(after, before)
    }

    // MARK: unfavoriteClip and the live star

    func testUnfavoriteThenUndoThenDeleteInFavorites() async throws {
        // Case: star the text clip; unfavorite it from History; restore (Undo); delete the favorite in
        //       Favorites; restore it; purge it after another delete.
        // Expected: unfavorite returns the favorite's id and emits historyChanged; the star is off and
        //           the favorite is in Recently Deleted; Undo turns the star on (same id); a delete in
        //           Favorites turns it off, restore on; after purge it stays off and unfavorite
        //           returns nil.
        let core = mac()
        let clips = try await core.history(search: "")
        let id = clips[1].id
        let fav = try await core.favoriteFromHistory(clipId: id).favoriteId
        let events = core.events()
        var seen: [CoreEvent] = []
        let listener = Task { for await e in events { seen.append(e); if e == .historyChanged { break } } }
        let removed = try await core.unfavoriteClip(id: id)
        XCTAssertEqual(removed, fav)
        _ = await listener.value
        XCTAssertTrue(seen.contains(.historyChanged))
        var c = try await clip(core, id)
        XCTAssertFalse(c.favorited)
        let trashIds = try await core.trash().map(\.id)
        XCTAssertEqual(trashIds, [fav])

        try await core.restore(ids: [fav])
        c = try await clip(core, id)
        XCTAssertTrue(c.favorited)

        try await core.delete(ids: [fav])
        c = try await clip(core, id)
        XCTAssertFalse(c.favorited, "a delete in Favorites turns the History star off")
        try await core.restore(ids: [fav])
        c = try await clip(core, id)
        XCTAssertTrue(c.favorited)

        try await core.delete(ids: [fav])
        try await core.purge(ids: [fav])
        c = try await clip(core, id)
        XCTAssertFalse(c.favorited)
        let none = try await core.unfavoriteClip(id: id)
        XCTAssertNil(none)
    }

    func testUnfavoriteOfANonFavoriteAndOfAnUnknownClip() async throws {
        // Case: unfavorite the never-starred link clip; unfavorite an unknown id.
        // Expected: nil (nothing changes); CoreError.notFound.
        let core = mac()
        let clips = try await core.history(search: "")
        let r = try await core.unfavoriteClip(id: clips[0].id)
        XCTAssertNil(r)
        await assertThrows(.notFound) { try await core.unfavoriteClip(id: "no-such-clip") }
    }

    func testEditingTheFavoriteKeepsTheStar() async throws {
        // Case: star the code clip, then rename it, pin it and move it in Favorites.
        // Expected: History still shows the star; unfavorite removes that same favorite.
        let core = mac()
        let clips = try await core.history(search: "")
        let fav = try await core.favoriteFromHistory(clipId: clips[4].id).favoriteId
        let other = try await core.createCollection(name: "Other", parentId: nil)
        try await core.update(id: fav, title: "Router", body: "ping 10.0.0.2", notes: nil)
        try await core.setPinned(id: fav, pinned: true)
        try await core.move(ids: [fav], toCollection: other)
        let c = try await clip(core, clips[4].id)
        XCTAssertTrue(c.favorited)
        let removed = try await core.unfavoriteClip(id: clips[4].id)
        XCTAssertEqual(removed, fav)
    }

    func testRemovingTheClipKeepsTheFavorite() async throws {
        // Case: save the text clip to "Keep", then remove the clip from History.
        // Expected: the favorite is still listed in Keep; unfavorite of the removed clip throws notFound.
        let core = mac()
        let clips = try await core.history(search: "")
        let keep = try await core.createCollection(name: "Keep", parentId: nil)
        let fav = try await core.saveClips(ids: [clips[1].id], toCollection: keep).favoriteIds[0]
        try await core.removeClips(ids: [clips[1].id])
        let listed = try await core.favorites(FavoriteQuery(collectionId: keep)).map(\.id)
        XCTAssertEqual(listed, [fav])
        await assertThrows(.notFound) { try await core.unfavoriteClip(id: clips[1].id) }
    }

    func testATeamFavoriteUnstarredOnOneMockLeavesTheLinkedOne() async throws {
        // Case: two linked mocks; the Mac saves its text clip to a Team collection, sync runs; then the
        //       Mac unstars it and sync runs again.
        // Expected: the iPhone has the favorite after the first sync and in Recently Deleted after the
        //           second.
        let macCore = mac()
        let phone = MockCore(deviceName: "iPhone", kind: .iphone)
        MockCore.link(macCore, phone)
        let clips = try await macCore.history(search: "")
        let family = try await macCore.createCollection(name: "Family", parentId: nil)
        try await macCore.setCollectionTeam(id: family, team: true)
        let fav = try await macCore.saveClips(ids: [clips[1].id], toCollection: family).favoriteIds[0]
        await macCore.syncNow()
        let arrived = await eventually { (try? await phone.favorite(id: fav))?.summary.collectionId == family }
        XCTAssertTrue(arrived, "in Family on the iPhone")
        _ = try await macCore.unfavoriteClip(id: clips[1].id)
        await macCore.syncNow()
        let trashed = await eventually { (try? await phone.trash().map(\.id)) == [fav] }
        XCTAssertTrue(trashed, "in Recently Deleted on the iPhone")
    }

    // MARK: SaveClipsText

    func testToastWording() {
        // Case: each kind of result, named collection "Recipes", Unsorted (nil), a device name.
        // Expected: exact English texts and flags per row.
        let table: [(SaveClipsResult, String?, String?, String, Bool, Bool)] = [
            (SaveClipsResult(saved: 1), "Recipes", nil, "Saved to “Recipes”", true, false),
            (SaveClipsResult(moved: 1), nil, nil, "Saved to “Unsorted”", true, false),
            (SaveClipsResult(saved: 2, moved: 1, alreadyThere: 1), "Recipes", nil, "4 saved to “Recipes”", true, false),
            (SaveClipsResult(saved: 2, notDownloaded: 1), "Recipes", "iPhone 17", "2 of 3 saved to “Recipes”", false, false),
            (SaveClipsResult(saved: 1, missing: 1, failed: 1), "Recipes", nil, "1 of 3 saved to “Recipes”", false, false),
            (SaveClipsResult(notDownloaded: 2), "Recipes", "iPhone 17", "Download it first: it's still on iPhone 17.", false, true),
            (SaveClipsResult(notDownloaded: 1), "Recipes", nil, "Download it first: it's still on your other device.", false, true),
            (SaveClipsResult(missing: 2), "Recipes", nil, CoreError.sourceMissing.errorDescription!, false, true),
            (SaveClipsResult(notDownloaded: 1, missing: 1), "Recipes", "Mac", "0 of 2 saved to “Recipes”", false, true),
        ]
        for (r, coll, device, text, all, none) in table {
            let t = SaveClipsText.toast(r, collection: coll, fromDevice: device)
            XCTAssertEqual(t, SaveClipsText.Toast(text: text, allSaved: all, nothingSaved: none), text)
        }
    }

    func testLabels() {
        // Case: the fixed labels and the selection count.
        // Expected: exact English source strings.
        XCTAssertEqual(SaveClipsText.saveToCollection, "Save to collection")
        XCTAssertEqual(SaveClipsText.removed, "Removed from Favorites")
        XCTAssertEqual(SaveClipsText.removeLabel, "Remove from Favorites")
        XCTAssertEqual(SaveClipsText.teamConfirmTitle, "Remove from Favorites for the team?")
        XCTAssertEqual(SaveClipsText.teamConfirmMessage,
                       "It's in a Team collection, so it leaves everyone's devices. You can restore it for 30 days.")
        XCTAssertEqual(SaveClipsText.teamConfirmButton, "Remove for everyone")
        XCTAssertEqual(SaveClipsText.select, "Select")
        XCTAssertEqual(SaveClipsText.selected(3), "3 selected")
        XCTAssertEqual(SaveClipsResult(saved: 1, moved: 2, alreadyThere: 3, notDownloaded: 4, missing: 5, failed: 6).inCollection, 6)
        XCTAssertEqual(SaveClipsResult(saved: 1, moved: 2, alreadyThere: 3, notDownloaded: 4, missing: 5, failed: 6).notSaved, 15)
    }
}
